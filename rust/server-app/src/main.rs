use abcdecoder_server::{
    host::dialog,
    http::{self, AppState},
    workspace::Workspace,
};
use anyhow::{Context, Result};
use std::io::Write;

fn parse_port(args: impl IntoIterator<Item = String>) -> Result<u16> {
    let mut args = args.into_iter();
    let mut port: Option<u16> = None;
    while let Some(arg) = args.next() {
        let value = if arg == "--port" {
            args.next()
                .ok_or_else(|| anyhow::anyhow!("--port requires a value in 0..=65535"))?
        } else if let Some(value) = arg.strip_prefix("--port=") {
            value.to_owned()
        } else {
            anyhow::bail!("unknown argument '{arg}'; expected --port <PORT> or --port=<PORT>");
        };
        if port.is_some() {
            anyhow::bail!("duplicate --port argument");
        }
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            anyhow::bail!("invalid --port value '{value}': expected an integer in 0..=65535");
        }
        let parsed = value
            .parse::<u16>()
            .with_context(|| format!("--port value '{value}' is out of range 0..=65535"))?;
        port = Some(parsed);
    }
    Ok(port.unwrap_or(http::DEFAULT_PORT))
}

fn main() -> Result<()> {
    let port = parse_port(std::env::args().skip(1))?;
    let (dialogs, receiver) = dialog::DialogHost::channel();
    let shutdown = dialogs.clone();
    let server = std::thread::spawn(move || -> Result<()> {
        let result = (|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                    .await
                    .with_context(|| format!("cannot bind ABCDecoder to 127.0.0.1:{port}"))?;
                let local = listener.local_addr()?;
                let workspace = Workspace::start()?;
                let router = http::router_with_port(
                    AppState {
                        workspace: workspace.clone(),
                        dialogs,
                    },
                    local.port(),
                );
                println!("ABCDecoder: http://{local}/");
                std::io::stdout().flush()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<u16> {
        parse_port(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn default_port_is_16566() {
        assert_eq!(parse(&[]).unwrap(), 16566);
    }

    #[test]
    fn accepts_port_zero_separate_and_equals_forms() {
        assert_eq!(parse(&["--port", "0"]).unwrap(), 0);
        assert_eq!(parse(&["--port", "8080"]).unwrap(), 8080);
        assert_eq!(parse(&["--port=8080"]).unwrap(), 8080);
        assert_eq!(parse(&["--port", "65535"]).unwrap(), 65535);
        assert_eq!(parse(&["--port=0"]).unwrap(), 0);
    }

    #[test]
    fn rejects_invalid_port_values() {
        for args in [
            &["--port"][..],
            &["--port="],
            &["--port", ""],
            &["--port", "abc"],
            &["--port=abc"],
            &["--port", "-1"],
            &["--port=-1"],
            &["--port", "65536"],
            &["--port=65536"],
            &["--port", "99999999999999999999"],
            &["--port", "80.5"],
            &["--port", "+80"],
            &["--port", " 80"],
            &["--port", "--port"],
        ] {
            assert!(parse(args).is_err(), "expected error for {args:?}");
        }
    }

    #[test]
    fn rejects_duplicate_port_arguments() {
        for args in [
            &["--port", "80", "--port", "81"][..],
            &["--port=80", "--port=80"],
            &["--port", "80", "--port=80"],
            &["--port=0", "--port", "8080"],
        ] {
            assert!(parse(args).is_err(), "expected error for {args:?}");
        }
    }

    #[test]
    fn rejects_unknown_flags_and_positional_arguments() {
        for args in [
            &["--help"][..],
            &["-p", "8080"],
            &["--host", "127.0.0.1"],
            &["--port0"],
            &["8080"],
            &["foo"],
            &["--port", "8080", "extra"],
        ] {
            assert!(parse(args).is_err(), "expected error for {args:?}");
        }
    }
}
