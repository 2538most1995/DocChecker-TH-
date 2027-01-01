//! File Watcher สำหรับเฝ้าดูไฟล์ `.docx` เมื่อผู้ใช้กดบันทึก (`Cmd+S`)
//!
//! ออกแบบเฉพาะสำหรับพฤติกรรม **Atomic Save** ของ Microsoft Word บน macOS:
//! - เฝ้าดู **โฟลเดอร์แม่** (NonRecursive) แทนการเฝ้าดูที่ตัวไฟล์โดยตรง
//!   เพราะ Word สร้างไฟล์ชั่วคราวแล้ว Rename ทับ ทำให้ inode ของไฟล์เปลี่ยนทุกครั้งที่กด `Cmd+S`
//! - คัดกรองเฉพาะ Event ที่ตรงกับชื่อไฟล์เป้าหมาย และข้ามไฟล์ล็อก `~$` / `~WRL`
//! - ทำ Debounce 280ms เพื่อรวม Event ย่อยหลายครั้งจาก FSEvents ให้วิเคราะห์เพียง 1 รอบต่อการกด Save

use crate::docx_parser::is_word_lock_or_temp_file;
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use thiserror::Error;

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(280);

#[derive(Debug, Error)]
pub enum WatchError {
    #[error("ไม่พบไฟล์เป้าหมาย '{0}'")]
    FileNotFound(String),

    #[error("ไม่สามารถระบุโฟลเดอร์แม่ของไฟล์ '{0}' ได้")]
    MissingParentDir(String),

    #[error("ไม่สามารถระบุชื่อไฟล์เป้าหมาย '{0}' ได้")]
    MissingFileName(String),

    #[error("ไม่สามารถเริ่ม File Watcher ได้: {0}")]
    Notify(#[from] notify::Error),
}

enum WatcherSignal {
    FsEvent(notify::Result<notify::Event>),
    Stop,
}

/// จัดการวงจรชีวิตของ File Watcher (ปิดอัตโนมัติเมื่อถูก Drop หรือเปลี่ยนไฟล์)
/// ออกแบบประหยัดพลังงานสูงสุด: เมื่อไม่มีการแก้ไขไฟล์ เธรดจะหลับแบบ Blocking (0% CPU / 0 wakeups)
pub struct DocxWatcherHandle {
    watched_path: PathBuf,
    signal_tx: Sender<WatcherSignal>,
    thread_handle: Option<JoinHandle<()>>,
}

impl DocxWatcherHandle {
    /// เริ่มเฝ้าดูไฟล์และเรียก `on_change(path)` ทุกครั้งที่ไฟล์ถูกบันทึกใหม่
    pub fn start<F>(target_path: PathBuf, mut on_change: F) -> Result<Self, WatchError>
    where
        F: FnMut(PathBuf) + Send + 'static,
    {
        if !target_path.exists() {
            return Err(WatchError::FileNotFound(target_path.display().to_string()));
        }

        let canonical_target = target_path.canonicalize().unwrap_or_else(|_| target_path.clone());
        let parent_dir = canonical_target
            .parent()
            .ok_or_else(|| WatchError::MissingParentDir(canonical_target.display().to_string()))?
            .to_path_buf();
        let target_file_name = canonical_target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| WatchError::MissingFileName(canonical_target.display().to_string()))?
            .to_string();

        let (signal_tx, signal_rx) = mpsc::channel::<WatcherSignal>();
        let fs_tx = signal_tx.clone();

        let mut watcher = RecommendedWatcher::new(
            move |res| {
                let _ = fs_tx.send(WatcherSignal::FsEvent(res));
            },
            Config::default(),
        )?;

        watcher.watch(&parent_dir, RecursiveMode::NonRecursive)?;

        let watched_for_thread = canonical_target.clone();
        let path_lower = canonical_target.to_string_lossy().to_ascii_lowercase();
        let is_cloud_office = (path_lower.contains("onedrive") || path_lower.contains("cloudstorage"))
            && !path_lower.ends_with(".pdf");

        let handle = thread::Builder::new()
            .name("docchecker-docx-watcher".to_string())
            .spawn(move || {
                let _active_watcher = watcher;
                let mut pending_deadline: Option<Instant> = None;
                let mut last_sig = file_signature(&watched_for_thread);

                loop {
                    let received = match pending_deadline {
                        Some(deadline) => {
                            let wait = deadline.saturating_duration_since(Instant::now());
                            if wait.is_zero() {
                                Err(RecvTimeoutError::Timeout)
                            } else {
                                signal_rx.recv_timeout(wait)
                            }
                        }
                        None if is_cloud_office => {
                            // เฉพาะไฟล์ Office บน OneDrive/CloudStorage ค่อยเช็กสำรองทุก 5 วินาที
                            signal_rx.recv_timeout(Duration::from_secs(5))
                        }
                        None => {
                            // ไฟล์ปกติและ PDF: หลับสนิทแบบ Blocking 0 wakeups/วินาที จนกว่า OS FSEvents จะแจ้งหรือถูกสั่งหยุด!
                            signal_rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                        }
                    };

                    match received {
                        Ok(WatcherSignal::Stop) => break,
                        Ok(WatcherSignal::FsEvent(Ok(event))) => {
                            if is_matching_save_event(&event, &target_file_name) {
                                pending_deadline = Some(Instant::now() + DEBOUNCE_WINDOW);
                            }
                        }
                        Ok(WatcherSignal::FsEvent(Err(_))) => {}
                        Err(RecvTimeoutError::Timeout) => {
                            if let Some(deadline) = pending_deadline {
                                if Instant::now() >= deadline {
                                    pending_deadline = None;
                                    if watched_for_thread.exists() {
                                        last_sig = file_signature(&watched_for_thread);
                                        on_change(watched_for_thread.clone());
                                    }
                                }
                            } else if is_cloud_office {
                                let cur_sig = file_signature(&watched_for_thread);
                                if cur_sig.is_some() && cur_sig != last_sig {
                                    pending_deadline = Some(Instant::now() + DEBOUNCE_WINDOW);
                                }
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|io_err| WatchError::Notify(notify::Error::io(io_err)))?;

        Ok(Self {
            watched_path: canonical_target,
            signal_tx,
            thread_handle: Some(handle),
        })
    }

    pub fn watched_path(&self) -> &Path {
        &self.watched_path
    }

    pub fn stop(mut self) {
        let _ = self.signal_tx.send(WatcherSignal::Stop);
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DocxWatcherHandle {
    fn drop(&mut self) {
        let _ = self.signal_tx.send(WatcherSignal::Stop);
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }
}

fn file_signature(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some((len, mtime))
}

fn is_matching_save_event(event: &notify::Event, target_file_name: &str) -> bool {
    let relevant_kind = matches!(
        event.kind,
        EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
    );
    if !relevant_kind {
        return false;
    }

    event.paths.iter().any(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|name| {
                !is_word_lock_or_temp_file(name)
                    && !name.starts_with(".~lock.")
                    && name == target_file_name
            })
            .unwrap_or(false)
    })
}
