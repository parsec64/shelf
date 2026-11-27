use shelf_session::{discovery::Discovery, server};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let discovery = Discovery::acquire()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = discovery.publish(listener.local_addr()?)?;
    println!("Shelf Session Manager\nListening on {}", endpoint.address);
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = server::serve(listener, endpoint.token) => result?,
        _ = tokio::signal::ctrl_c() => (),
        _ = terminate.recv() => (),
    }
    Ok(())
}
