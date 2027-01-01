use super::*;
use std::sync::mpsc;

#[derive(Debug, PartialEq)]
enum Cmd {
    Seek(u32),
    Volume(u32),
    Stop,
}

fn is_stop(c: &Cmd) -> bool {
    matches!(c, Cmd::Stop)
}

fn is_seek(c: &Cmd) -> bool {
    matches!(c, Cmd::Seek(_))
}

#[test]
fn batch_coalesces_multiple_seeks_keeping_latest_in_order() {
    let (tx, rx) = mpsc::channel::<Cmd>();
    tx.send(Cmd::Seek(1)).unwrap();
    tx.send(Cmd::Volume(7)).unwrap();
    tx.send(Cmd::Seek(2)).unwrap();
    tx.send(Cmd::Volume(8)).unwrap();
    tx.send(Cmd::Seek(3)).unwrap();
    match drain_command_batch(&rx, 64, is_stop, is_seek) {
        CommandBatch::Commands(cmds) => {
            assert_eq!(cmds, vec![Cmd::Volume(7), Cmd::Volume(8), Cmd::Seek(3)]);
        }
        CommandBatch::Stop => panic!("不该判为停止"),
    }
}

#[test]
fn batch_stop_wins_even_after_queued_seeks() {
    let (tx, rx) = mpsc::channel::<Cmd>();
    tx.send(Cmd::Seek(1)).unwrap();
    tx.send(Cmd::Seek(2)).unwrap();
    tx.send(Cmd::Stop).unwrap();
    assert!(matches!(
        drain_command_batch(&rx, 64, is_stop, is_seek),
        CommandBatch::Stop
    ));
}

#[test]
fn batch_disconnect_is_stop() {
    let (tx, rx) = mpsc::channel::<Cmd>();
    drop(tx);
    assert!(matches!(
        drain_command_batch(&rx, 64, is_stop, is_seek),
        CommandBatch::Stop
    ));
}

#[test]
fn batch_empty_returns_empty_commands() {
    let (_tx, rx) = mpsc::channel::<Cmd>();
    match drain_command_batch(&rx, 64, is_stop, is_seek) {
        CommandBatch::Commands(cmds) => assert!(cmds.is_empty()),
        CommandBatch::Stop => panic!("不该判为停止"),
    }
}

#[test]
fn bounded_join_detaches_slow_worker() {
    let (tx, rx) = mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let _ = rx.recv_timeout(std::time::Duration::from_millis(400));
    });
    let joined = join_handle_bounded(handle, std::time::Duration::from_millis(30));
    assert!(!joined, "超时线程不应被等待结束");
    drop(tx);
}

#[test]
fn bounded_join_reaps_finished_worker() {
    let handle = std::thread::spawn(|| {});
    assert!(join_handle_bounded(
        handle,
        std::time::Duration::from_secs(1)
    ));
}
