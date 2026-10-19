//! Regression probe: native main-queue work must run while the chooser is idle.
//! This does not synthesize input or open a file dialog.
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use abcdecoder_server::host::dialog::{self, DialogHost};
    use std::{sync::mpsc, time::Duration};
    let (host, receiver) = DialogHost::channel();
    let worker = std::thread::spawn(move || -> anyhow::Result<()> {
        let (sent, received) = mpsc::channel();
        // Repeat after an idle interval: one startup drain is insufficient.
        let result = (|| {
            for round in 0..3 {
                let sent = sent.clone();
                dispatch2::DispatchQueue::main().exec_async(move || {
                    let _ = sent.send(round);
                });
                anyhow::ensure!(received.recv_timeout(Duration::from_secs(2))? == round);
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        })();
        host.shutdown();
        result
    });
    dialog::serve(receiver);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("probe worker panicked"))??;
    println!("native main-queue callbacks: 3/3; idle and shutdown responsive");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("macOS event-loop probe is not applicable on this platform");
}
