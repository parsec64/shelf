use shelf_session::{
    ClientId, ClientMessage, Role, ServerMessage, connect, discovery, read_frame, write_frame,
};
use std::{process::Stdio, time::Duration};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::{sleep, timeout},
};

async fn manager() -> (tempfile::TempDir, Child, discovery::Endpoint) {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("instance");
    let child = Command::new(env!("CARGO_BIN_EXE_shelf-session"))
        .arg("--parent-pipe")
        .env("SHELF_RUNTIME_DIR", &directory)
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let endpoint = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(endpoint) = discovery::load_from(&directory) {
                break endpoint;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    (root, child, endpoint)
}

async fn assert_only_client(gui: &mut TcpStream, expected: ClientId) {
    write_frame(gui, &ClientMessage::List).await.unwrap();
    let ServerMessage::Snapshot { terminals } = read_frame(gui).await.unwrap() else {
        panic!("expected a terminal list");
    };
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].id, expected);
}

#[tokio::test]
async fn separate_owners_have_independent_registries_and_lifetimes() {
    timeout(Duration::from_secs(10), async {
        let (_dir_a, mut a, endpoint_a) = manager().await;
        let (_dir_b, mut b, endpoint_b) = manager().await;
        let id_a = ClientId::new();
        let id_b = ClientId::new();
        let role = |id| Role::Terminal {
            id,
            name: "Development".into(),
            shell: "bash".into(),
        };
        let mut cli_a = connect(&endpoint_a, role(id_a)).await.unwrap();
        let _cli_b = connect(&endpoint_b, role(id_b)).await.unwrap();
        let mut gui_a = connect(&endpoint_a, Role::Gui).await.unwrap();
        let mut gui_b = connect(&endpoint_b, Role::Gui).await.unwrap();
        assert_only_client(&mut gui_a, id_a).await;
        assert_only_client(&mut gui_b, id_b).await;

        drop(a.stdin.take());
        assert!(a.wait().await.unwrap().success());
        while read_frame::<_, ServerMessage>(&mut cli_a).await.is_ok() {}
        assert!(b.try_wait().unwrap().is_none());
        assert_only_client(&mut gui_b, id_b).await;
        drop(b.stdin.take());
        assert!(b.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
