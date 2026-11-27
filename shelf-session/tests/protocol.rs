use shelf_session::discovery::Endpoint;
use shelf_session::*;
use tokio::{
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};

async fn receive(stream: &mut TcpStream) -> ServerMessage {
    timeout(Duration::from_secs(3), read_frame(stream))
        .await
        .unwrap()
        .unwrap()
}
async fn state(stream: &mut TcpStream, id: ClientId, expected: ExecutionState) -> Terminal {
    loop {
        if let ServerMessage::Snapshot { terminals } = receive(stream).await
            && let Some(terminal) = terminals
                .into_iter()
                .find(|t| t.id == id && t.state == expected)
        {
            return terminal;
        }
    }
}
async fn removed(stream: &mut TcpStream, id: ClientId) {
    loop {
        if let ServerMessage::Snapshot { terminals } = receive(stream).await {
            assert!(terminals.iter().all(|t| t.connected));
            if !terminals.iter().any(|t| t.id == id) {
                return;
            }
            panic!("Disconnected execution must not be reported as completed or idle");
        }
    }
}
async fn setup() -> (Endpoint, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Endpoint {
        address: listener.local_addr().unwrap(),
        token: "test-secret".into(),
    };
    let token = endpoint.token.clone();
    let handle = tokio::spawn(async {
        server::serve(listener, token).await.unwrap();
    });
    (endpoint, handle)
}
async fn terminal(endpoint: &Endpoint, id: ClientId) -> TcpStream {
    connect(
        endpoint,
        Role::Terminal {
            id,
            name: "Development".into(),
            shell: "bash".into(),
        },
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn authentication_and_registration_validation() {
    let (endpoint, server) = setup().await;
    let wrong = Endpoint {
        address: endpoint.address,
        token: "wrong".into(),
    };
    assert!(connect(&wrong, Role::Gui).await.is_err());
    let mut unauthenticated = TcpStream::connect(endpoint.address).await.unwrap();
    write_frame(&mut unauthenticated, &ClientMessage::List)
        .await
        .unwrap();
    assert!(matches!(
        receive(&mut unauthenticated).await,
        ServerMessage::Error { .. }
    ));
    assert!(
        connect(
            &endpoint,
            Role::Terminal {
                id: ClientId::new(),
                name: "escape\x1b".into(),
                shell: "bash".into()
            }
        )
        .await
        .is_err()
    );
    let id = ClientId::new();
    let _cli = terminal(&endpoint, id).await;
    assert!(
        connect(
            &endpoint,
            Role::Terminal {
                id,
                name: "Duplicate".into(),
                shell: "bash".into()
            }
        )
        .await
        .is_err()
    );
    server.abort();
}
#[tokio::test]
async fn concurrent_requests_reserve_once_and_enforce_ownership() {
    let (endpoint, server) = setup().await;
    let id = ClientId::new();
    let mut cli = terminal(&endpoint, id).await;
    let mut gui = connect(&endpoint, Role::Gui).await.unwrap();
    let mut other = connect(&endpoint, Role::Gui).await.unwrap();
    state(&mut gui, id, ExecutionState::Idle).await;
    state(&mut other, id, ExecutionState::Idle).await;
    let request = ClientMessage::Execute {
        terminal_id: id,
        command: "sleep 30".into(),
    };
    let (a, b) = tokio::join!(
        write_frame(&mut gui, &request),
        write_frame(&mut other, &request)
    );
    a.unwrap();
    b.unwrap();
    let execution_id = match receive(&mut cli).await {
        ServerMessage::Execute { execution_id, .. } => execution_id,
        e => panic!("{e:?}"),
    };
    state(&mut gui, id, ExecutionState::Starting).await;
    state(&mut other, id, ExecutionState::Starting).await;
    tokio::select! {
        event = receive(&mut gui) => assert!(matches!(event, ServerMessage::Error { .. })),
        event = receive(&mut other) => assert!(matches!(event, ServerMessage::Error { .. })),
    }
    assert!(
        timeout(
            Duration::from_millis(100),
            read_frame::<_, ServerMessage>(&mut cli)
        )
        .await
        .is_err(),
        "Only one dispatch is allowed"
    );
    // A GUI cannot forge completion, and a stale execution cannot release the slot.
    write_frame(&mut gui, &ClientMessage::Started { execution_id })
        .await
        .unwrap();
    assert!(matches!(
        receive(&mut gui).await,
        ServerMessage::Error { .. }
    ));
    write_frame(
        &mut cli,
        &ClientMessage::Finished {
            outcome: Outcome {
                execution_id: ExecutionId::new(),
                exit_code: Some(0),
                error: None,
            },
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        receive(&mut cli).await,
        ServerMessage::Error { .. }
    ));
    write_frame(&mut cli, &ClientMessage::Started { execution_id })
        .await
        .unwrap();
    state(&mut gui, id, ExecutionState::Running).await;
    write_frame(
        &mut gui,
        &ClientMessage::Stop {
            terminal_id: id,
            execution_id,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        receive(&mut cli).await,
        ServerMessage::Stop { .. }
    ));
    state(&mut gui, id, ExecutionState::Stopping).await;
    write_frame(
        &mut cli,
        &ClientMessage::Finished {
            outcome: Outcome {
                execution_id,
                exit_code: Some(137),
                error: None,
            },
        },
    )
    .await
    .unwrap();
    state(&mut gui, id, ExecutionState::Finished).await;
    let idle = state(&mut gui, id, ExecutionState::Idle).await;
    assert_eq!(idle.last_result.unwrap().exit_code, Some(137));
    assert_eq!(idle.execution_id, None);
    // The next request is accepted; dropping the CLI leaves an unknown outcome.
    write_frame(&mut gui, &request).await.unwrap();
    receive(&mut cli).await;
    state(&mut gui, id, ExecutionState::Starting).await;
    drop(cli);
    removed(&mut gui, id).await;
    write_frame(&mut gui, &request).await.unwrap();
    assert!(matches!(
        receive(&mut gui).await,
        ServerMessage::Error { .. }
    ));
    server.abort();
}
#[tokio::test]
async fn local_commands_and_spawn_failure_share_the_lifecycle() {
    let (endpoint, server) = setup().await;
    let id = ClientId::new();
    let mut cli = terminal(&endpoint, id).await;
    let mut gui = connect(&endpoint, Role::Gui).await.unwrap();
    state(&mut gui, id, ExecutionState::Idle).await;
    write_frame(
        &mut cli,
        &ClientMessage::Execute {
            terminal_id: ClientId::new(),
            command: "true".into(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        receive(&mut cli).await,
        ServerMessage::Error { .. }
    ));
    write_frame(
        &mut cli,
        &ClientMessage::Execute {
            terminal_id: id,
            command: "true".into(),
        },
    )
    .await
    .unwrap();
    let execution_id = match receive(&mut cli).await {
        ServerMessage::Execute { execution_id, .. } => execution_id,
        e => panic!("{e:?}"),
    };
    state(&mut gui, id, ExecutionState::Starting).await;
    // Stop while Starting must not be overwritten by a late Started report.
    write_frame(
        &mut gui,
        &ClientMessage::Stop {
            terminal_id: id,
            execution_id,
        },
    )
    .await
    .unwrap();
    receive(&mut cli).await;
    state(&mut gui, id, ExecutionState::Stopping).await;
    write_frame(&mut cli, &ClientMessage::Started { execution_id })
        .await
        .unwrap();
    state(&mut gui, id, ExecutionState::Stopping).await;
    write_frame(
        &mut cli,
        &ClientMessage::Finished {
            outcome: Outcome {
                execution_id,
                exit_code: None,
                error: Some("spawn failed".into()),
            },
        },
    )
    .await
    .unwrap();
    state(&mut gui, id, ExecutionState::Failed).await;
    state(&mut gui, id, ExecutionState::Idle).await;
    write_frame(&mut cli, &ClientMessage::Unregister)
        .await
        .unwrap();
    removed(&mut gui, id).await;
    server.abort();
}

#[tokio::test]
async fn acceptance_is_private_and_sessions_run_independently() {
    let (endpoint, server) = setup().await;
    let a = ClientId::new();
    let b = ClientId::new();
    let mut cli_a = terminal(&endpoint, a).await;
    let mut cli_b = terminal(&endpoint, b).await;
    let mut gui = connect(&endpoint, Role::Gui).await.unwrap();
    let mut observer = connect(&endpoint, Role::Gui).await.unwrap();
    receive(&mut gui).await;
    receive(&mut observer).await;
    for (id, cli) in [(a, &mut cli_a), (b, &mut cli_b)] {
        write_frame(
            &mut gui,
            &ClientMessage::Execute {
                terminal_id: id,
                command: "sleep 30".into(),
            },
        )
        .await
        .unwrap();
        let execution_id = loop {
            match receive(&mut gui).await {
                ServerMessage::ExecutionAccepted {
                    terminal_id,
                    execution_id,
                } => {
                    assert_eq!(terminal_id, id);
                    break execution_id;
                }
                // Another GUI's connection may have queued an earlier snapshot.
                ServerMessage::Snapshot { .. } => (),
                event => panic!("Expected acceptance, got {event:?}"),
            }
        };
        assert!(
            matches!(receive(cli).await, ServerMessage::Execute { execution_id: eid, .. } if eid == execution_id)
        );
        state(&mut gui, id, ExecutionState::Starting).await;
        assert!(
            matches!(receive(&mut observer).await, ServerMessage::Snapshot { .. }),
            "Observers must not receive our acceptance"
        );
        write_frame(cli, &ClientMessage::Started { execution_id })
            .await
            .unwrap();
        state(&mut gui, id, ExecutionState::Running).await;
        state(&mut observer, id, ExecutionState::Running).await;
    }
    drop(cli_a);
    removed(&mut gui, a).await;
    removed(&mut observer, a).await;
    write_frame(&mut gui, &ClientMessage::List).await.unwrap();
    let remaining = match receive(&mut gui).await {
        ServerMessage::Snapshot { terminals } => terminals,
        event => panic!("{event:?}"),
    };
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, b);
    assert_eq!(remaining[0].state, ExecutionState::Running);
    let execution_id = remaining[0].execution_id.unwrap();
    write_frame(
        &mut gui,
        &ClientMessage::Stop {
            terminal_id: b,
            execution_id,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(receive(&mut gui).await, ServerMessage::StopAccepted { terminal_id, execution_id: eid } if terminal_id == b && eid == execution_id)
    );
    assert!(
        matches!(receive(&mut cli_b).await, ServerMessage::Stop { execution_id: eid } if eid == execution_id)
    );
    state(&mut gui, b, ExecutionState::Stopping).await;
    drop(cli_b);
    removed(&mut gui, b).await;
    // The old connection's reservation must not leak into a newly registered ID.
    let _reconnected = terminal(&endpoint, a).await;
    state(&mut gui, a, ExecutionState::Idle).await;
    server.abort();
}
