//! Manual platform verification using the production main-thread dispatcher.
use abcdecoder_server::host::dialog::{self, DialogHost};

fn main() -> anyhow::Result<()> {
    let (host, receiver) = DialogHost::channel();
    let worker = std::thread::spawn(move || -> anyhow::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let result = runtime.block_on(host.choose());
        host.shutdown();
        let path = result?;
        println!(
            "{}",
            serde_json::json!({"selected": path, "cancelled": path.is_none()})
        );
        Ok(())
    });
    dialog::serve(receiver);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("dialog requester panicked"))?
}
