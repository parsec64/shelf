#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let owned =
        std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--parent-pipe"));
    shelf_session::manager::run(owned).await
}
