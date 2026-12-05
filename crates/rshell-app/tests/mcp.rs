#![cfg(windows)]

use rshell_core::mcp::{self, Access, Connection, Policy, Settings};
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};
use uuid::Uuid;

#[tokio::test]
async fn external_mcp_stdio_negotiates_calls_cancels_and_disconnects_on_revocation() {
    let folder = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let settings = Settings {
        enabled: true,
        default_access: Access::ReadOnly,
        connections: vec![Connection {
            id,
            name: "test".into(),
            enabled: true,
            read: true,
            write: true,
            inherit_access: true,
        }],
        ..Settings::default()
    };
    let (policy, receiver) = watch::channel(Policy {
        settings,
        revision: 1,
    });
    let (calls, mut inbox) = mpsc::channel(16);
    let (status, mut ready) = watch::channel(String::new());
    let path = folder.path().to_owned();
    let service = tokio::spawn(mcp::serve(path, receiver, calls, status, Arc::new(|| {})));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready.borrow_and_update().contains("运行中") {
            ready.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rshell"))
        .args([
            "--mcp-server",
            "--connection",
            &id.to_string(),
            "--config-dir",
        ])
        .arg(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    async fn send(input: &mut tokio::process::ChildStdin, message: Value) {
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    macro_rules! received {
        () => {{
            let line = tokio::time::timeout(Duration::from_secs(5), output.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        }};
    }
    send(&mut input,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"stdio-check","version":"1"},"capabilities":{}}})).await;
    assert_eq!(received!()["result"]["protocolVersion"], "2025-11-25");
    send(
        &mut input,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    assert_eq!(received!()["result"]["tools"].as_array().unwrap().len(), 2);
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_terminal"}}),
    )
    .await;
    let read = inbox.recv().await.unwrap();
    assert_eq!(read.client, "stdio-check");
    assert_eq!(read.connection.id, id);
    assert!(read.connection.read);
    assert!(!read.connection.write);
    assert_eq!(read.method, "read_terminal");
    read.reply
        .send(mcp::result(json!({"text":"example"}), false))
        .unwrap();
    assert_eq!(received!()["result"]["isError"], false);
    send(&mut input,json!({"jsonrpc":"2.0","id":"cmd","method":"tools/call","params":{"name":"execute_command","arguments":{"command":"Get-Location"}}})).await;
    let command = inbox.recv().await.unwrap();
    send(
        &mut input,
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"cmd"}}),
    )
    .await;
    assert!(
        received!()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("cancelled")
    );
    assert!(command.reply.is_closed());
    policy.send_modify(|p| {
        p.settings.connections.clear();
        p.revision += 1;
    });
    assert!(
        tokio::time::timeout(Duration::from_secs(5), output.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    assert!(child.wait().await.unwrap().success());
    drop(policy);
    tokio::time::timeout(Duration::from_secs(5), service)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!folder.path().join("mcp-runtime.json").exists());
}
