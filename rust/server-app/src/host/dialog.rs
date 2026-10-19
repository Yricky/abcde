use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tokio::sync::oneshot;

pub struct PendingChoice {
    reply: oneshot::Sender<Option<PathBuf>>,
    _permit: DialogPermit,
}
struct DialogPermit(Arc<AtomicBool>);
impl Drop for DialogPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
pub enum MainThreadRequest {
    Choose(PendingChoice),
    Shutdown,
}
#[derive(Clone)]
pub struct DialogHost {
    sender: mpsc::Sender<MainThreadRequest>,
    busy: Arc<AtomicBool>,
}
impl DialogHost {
    pub fn channel() -> (Self, mpsc::Receiver<MainThreadRequest>) {
        // A permit bounds this queue to one chooser, including the active dialog.
        // Shutdown can always be enqueued even while the modal dialog is active.
        let (sender, receiver) = mpsc::channel();
        (
            Self {
                sender,
                busy: Arc::default(),
            },
            receiver,
        )
    }
    pub async fn choose(&self) -> anyhow::Result<Option<PathBuf>> {
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow::anyhow!("dialog_busy: a file chooser is already pending"))?;
        let (reply, receive) = oneshot::channel();
        self.sender
            .send(MainThreadRequest::Choose(PendingChoice {
                reply,
                _permit: DialogPermit(self.busy.clone()),
            }))
            .map_err(|_| anyhow::anyhow!("file chooser host stopped"))?;
        Ok(receive.await?)
    }
    pub fn shutdown(&self) {
        let _ = self.sender.send(MainThreadRequest::Shutdown);
    }
}
/// Must execute on the process main thread. rfd owns the modal event loop only
/// while a chooser is open; AppKit must continue receiving events after it ends.
pub fn serve(receiver: mpsc::Receiver<MainThreadRequest>) {
    #[cfg(target_os = "macos")]
    {
        let pump = macos::EventPump::new();
        loop {
            match receiver.try_recv() {
                Ok(request) => {
                    if !handle(request) {
                        break;
                    }
                    pump.tick();
                }
                Err(mpsc::TryRecvError::Empty) => pump.tick(),
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    while let Ok(request) = receiver.recv() {
        if !handle(request) {
            break;
        }
    }
}
fn handle(request: MainThreadRequest) -> bool {
    match request {
        MainThreadRequest::Shutdown => return false,
        MainThreadRequest::Choose(PendingChoice { reply, _permit }) => {
            if reply.is_closed() {
                return true;
            }
            let path = rfd::FileDialog::new()
                .set_title("ABCDecoder — 打开文件")
                .add_filter("OpenHarmony", &["hap", "abc", "index"])
                .add_filter("所有文件", &["*"])
                .pick_file();
            drop(_permit);
            let _ = reply.send(path);
        }
    }
    true
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{
        MainThreadMarker,
        rc::{Retained, autoreleasepool},
    };
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

    pub(super) struct EventPump(Retained<NSApplication>);
    impl EventPump {
        pub(super) fn new() -> Self {
            let main = MainThreadMarker::new().expect("native chooser must run on main thread");
            let app = NSApplication::sharedApplication(main);
            // No application window or Dock entry. rfd temporarily enables its
            // chooser and restores this policy when its modal session ends.
            app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
            app.finishLaunching();
            Self(app)
        }
        pub(super) fn tick(&self) {
            autoreleasepool(|_| {
                // Waiting inside AppKit services native close animations, XPC
                // replies and main-queue callbacks. Blocking on Receiver::recv
                // here leaves cancelled panels invisible but unresponsive.
                let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
                let event = self.0.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    // Foundation's process-lifetime default-mode constant.
                    unsafe { NSDefaultRunLoopMode },
                    true,
                );
                if let Some(event) = event {
                    self.0.sendEvent(&event);
                }
                self.0.updateWindows();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn chooser_is_exclusive_until_completed_and_shutdown_is_not_dropped() {
        let (host, receiver) = DialogHost::channel();
        let task_host = host.clone();
        let first = tokio::spawn(async move { task_host.choose().await });
        tokio::task::yield_now().await;
        let MainThreadRequest::Choose(pending) = receiver.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            host.choose()
                .await
                .unwrap_err()
                .to_string()
                .contains("dialog_busy")
        );
        host.shutdown();
        assert!(matches!(
            receiver.try_recv().unwrap(),
            MainThreadRequest::Shutdown
        ));
        let PendingChoice { reply, _permit } = pending;
        drop(_permit);
        reply.send(None).unwrap();
        assert_eq!(first.await.unwrap().unwrap(), None);
        assert!(!host.busy.load(Ordering::Acquire));
    }
    #[tokio::test]
    async fn disconnected_host_releases_permit() {
        let (host, receiver) = DialogHost::channel();
        drop(receiver);
        assert!(host.choose().await.is_err());
        assert!(!host.busy.load(Ordering::Acquire));
    }
}
