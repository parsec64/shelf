use shelf_session::{discovery::Discovery, server};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let owned =
        std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--parent-pipe"));
    let discovery = Discovery::acquire()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = discovery.publish(listener.local_addr()?)?;
    println!("Shelf Session Manager\nListening on {}", endpoint.address);
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = server::serve(listener, endpoint.token) => result?,
        _ = tokio::signal::ctrl_c() => (),
        _ = terminate.recv() => (),
        _ = parent_closed(), if owned => (),
    }
    Ok(())
}

async fn parent_closed() {
    let (closed, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = closed.send(());
    });
    let _ = wait.await;
}
