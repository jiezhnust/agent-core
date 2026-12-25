use super::*;
use std::{io::{BufRead, Read, Write}, net::TcpListener, sync::mpsc, time::Instant};

const FIRST: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
const END: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn read_request(socket: &std::net::TcpStream) {
    let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" { break; }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    reader.read_exact(&mut vec![0; length]).unwrap();
}

#[test]
fn cancel_interrupts_silent_network_and_client_can_be_reused() {
    for mode in ["headers", "body", "metadata"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/chat/completions", listener.local_addr().unwrap());
        let cancel = CancellationToken::default();
        let trigger = cancel.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            read_request(&socket);
            if mode == "body" {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
                socket.write_all(FIRST.as_bytes()).unwrap();
                socket.flush().unwrap();
            }
            ready_tx.send(()).unwrap();
            let mut byte = [0];
            match socket.read(&mut byte) {
                Ok(0) => {},
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {},
                other => panic!("cancel did not disconnect the peer: {other:?}"),
            }
            drop(socket);
            let (mut next, _) = listener.accept().unwrap();
            next.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            read_request(&next);
            next.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            next.write_all(FIRST.as_bytes()).unwrap();
            next.write_all(END.as_bytes()).unwrap();
        });
        let stopper = std::thread::spawn(move || {
            ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if mode == "body" { std::thread::sleep(Duration::from_millis(100)); }
            trigger.cancel();
        });
        let mut model = HttpModel::new(url, "test".into(), "test".into()).unwrap();
        model.client = Client::builder().no_proxy().build().unwrap();
        let start = Instant::now();
        let mut partial = String::new();
        let error = if mode == "metadata" { model.limits_cancellable(&cancel).unwrap_err() }
            else { model.stream_cancellable(&[Message::User("hi".into())], &[], &cancel,
                &mut |s| partial.push_str(s)).unwrap_err() };
        assert_eq!(error, agent_core::CANCELLED);
        assert!(start.elapsed() < Duration::from_secs(2), "cancel waited for network timeout");
        if mode == "body" { assert_eq!(partial, "partial"); }
        assert!(model.stream(&[Message::User("next".into())], &[], &mut |_| {}).is_ok());
        stopper.join().unwrap();
        server.join().unwrap();
    }
}
