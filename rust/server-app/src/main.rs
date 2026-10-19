use abcdecoder_server::{
    host::dialog,
    http::{self, AppState},
    workspace::Workspace,
};
use anyhow::{Context, Result};
fn main() -> Result<()> {
    let (dialogs, receiver) = dialog::DialogHost::channel();
    let shutdown = dialogs.clone();
    let server = std::thread::spawn(move || -> Result<()> {
        let result = (|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:16566")
                    .await
                    .context("cannot bind ABCDecoder to 127.0.0.1:16566")?;
                let workspace = Workspace::start()?;
                let router = http::router(AppState {
                    workspace: workspace.clone(),
                    dialogs,
                });
                println!("ABCDecoder: http://127.0.0.1:16566/");
                let result = axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        let _ = tokio::signal::ctrl_c().await;
                    })
                    .await;
                workspace.shutdown();
                result.context("ABCDecoder HTTP server failed")
            })
        })();
        shutdown.shutdown();
        result
    });
    // rfd's macOS chooser must run on the main thread of a headless executable.
    dialog::serve(receiver);
    server
        .join()
        .map_err(|_| anyhow::anyhow!("HTTP worker panicked"))?
}
