use super::*;
use serde_json::json;

fn song(path: &str, title: &str, artist: &str, duration: f64) -> Value {
    json!({ "path": path, "title": title, "name": title, "artist": artist, "duration": duration })
}

fn run(state_v: &Value, ops: Value) -> ApplyResult {
    apply_sync_ops(state_v, &ops).expect("apply_sync_ops 失败")
}

#[test]
fn create_playlist_新建歌单并解析本地路径() {
    let local = song("C:/Music/a.mp3", "Song A", "Artist", 180.0);
    let st = json!({ "playlists": [], "library": [local] });
    let ops = json!([{
        "type": "create_playlist",
        "playlist": {
            "id": "pl-1", "name": "云端歌单", "cloudId": "c-1", "cloudCoverUrl": "http://cover",
            "isFavorite": true, "createdAt": "2026-01-01",
            "songs": [{ "path": "C:/Music/a.mp3", "title": "Song A", "artist": "Artist" }],
        },
    }]);

    let r = run(&st, ops);

    assert_eq!(r.created_playlists, 1);
    let pl = &r.new_state["playlists"][0];
    assert_eq!(pl["cloudId"], "c-1");
    assert_eq!(pl["isCloud"], true);
    assert_eq!(pl["cloudCoverUrl"], "http://cover");
    assert_eq!(pl["songPaths"], json!(["C:/Music/a.mp3"]));
    assert_eq!(r.extra_songs.len(), 1);
}

#[test]
fn create_playlist_按_cloudId_命中既有歌单时走合并而非重复建单() {
    let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["C:/Music/old.mp3"], "cloudId": "c-1",
        }] });
    let ops = json!([{
        "type": "create_playlist",
        "playlist": {
            "id": "pl-1", "name": "云端歌单", "cloudId": "c-1",
            "songs": [{ "path": "C:/Music/new.mp3", "title": "New", "artist": "A" }],
        },
    }]);

    let r = run(&st, ops);

    assert_eq!(r.created_playlists, 0);
    assert_eq!(r.merged_playlists, 1);
    let pl = &r.new_state["playlists"][0];
    assert_eq!(
        pl["songPaths"],
        json!(["C:/Music/old.mp3", "C:/Music/new.mp3"])
    );
    assert_eq!(pl["isCloud"], true);
}

#[test]
fn create_playlist_在_cloudId_缺失时按本地_id_兜底匹配() {
    let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
    let ops = json!([{
        "type": "create_playlist",
        "playlist": { "id": "pl-1", "name": "云端歌单", "cloudId": "c-1", "songs": [] },
    }]);

    let r = run(&st, ops);

    assert_eq!(r.created_playlists, 0);
    assert_eq!(r.merged_playlists, 1);
    assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");
}

#[test]
fn add_songs_只追加本地没有的歌曲并按_path_去重() {
    let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["C:/Music/a.mp3"], "cloudId": "c-1",
            "songs": [song("C:/Music/a.mp3", "Song A", "Artist", 180.0)],
        }] });
    let ops = json!([{
        "type": "add_songs", "cloudId": "c-1",
        "songs": [
            { "path": "C:/Music/a.mp3", "title": "Song A", "artist": "Artist" },
            { "path": "C:/Music/b.mp3", "title": "Song B", "artist": "Artist" },
        ],
    }]);

    let r = run(&st, ops);

    assert_eq!(r.added_songs, 1);
    let pl = &r.new_state["playlists"][0];
    assert_eq!(pl["songPaths"], json!(["C:/Music/a.mp3", "C:/Music/b.mp3"]));
    assert_eq!(pl["songs"].as_array().unwrap().len(), 2);
}

#[test]
fn add_songs_过滤_cloudKeep_与_pendingDeleted_中的歌曲() {
    let st = json!({
        "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [], "cloudId": "c-1" }],
        "cloudKeep": { "c-1": ["keep://1"] },
        "pendingDeleted": { "c-1": ["pending://1"] },
    });
    let ops = json!([{
        "type": "add_songs", "cloudId": "c-1",
        "songs": [
            { "path": "keep://1" },
            { "path": "pending://1" },
            { "path": "lx://ok/1" },
        ],
    }]);

    let r = run(&st, ops);

    assert_eq!(
        r.new_state["playlists"][0]["songPaths"],
        json!(["lx://ok/1"])
    );
    assert_eq!(r.added_songs, 1);
}

#[test]
fn add_songs_无命中歌单时跳过() {
    let st = json!({ "playlists": [] });
    let ops =
        json!([{ "type": "add_songs", "cloudId": "missing", "songs": [{ "path": "lx://x/1" }] }]);

    let r = run(&st, ops);

    assert_eq!(r.merged_playlists, 0);
    assert_eq!(r.new_state["playlists"].as_array().unwrap().len(), 0);
}

#[test]
fn add_songs_在_cloudId_未命中时按_id_字段兜底匹配() {
    let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
    let ops = json!([{
        "type": "add_songs", "cloudId": "c-1", "id": "pl-1",
        "songs": [{ "path": "lx://ok/1" }],
    }]);

    let r = run(&st, ops);

    assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");
    assert_eq!(r.added_songs, 1);
}

#[test]
fn id_兜底命中时回写_cloudId_已有一致_cloudId_时不重复写() {
    // 未命中 cloudId：回写
    let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
    let r = run(
        &st,
        json!([{ "type": "add_songs", "cloudId": "c-1", "id": "pl-1", "songs": [] }]),
    );
    assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");

    // 已有一致 cloudId：meta 为空，不覆盖
    let st2 = json!({ "playlists": [{ "id": "pl-2", "name": "已有", "songPaths": ["a"], "cloudId": "c-9" }] });
    let r2 = run(
        &st2,
        json!([{ "type": "add_songs", "cloudId": "c-9", "songs": [] }]),
    );
    assert_eq!(r2.new_state["playlists"][0]["cloudId"], "c-9");
}

#[test]
fn remove_songs_过滤墓碑路径_songPaths_与_songs_元数据同步清理() {
    let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["a", "b", "c"], "cloudId": "c-1",
            "songs": [song("a", "A", "x", 1.0), song("b", "B", "x", 1.0), song("c", "C", "x", 1.0)],
        }] });
    let ops = json!([{ "type": "remove_songs", "cloudId": "c-1", "paths": ["a", "c"] }]);

    let r = run(&st, ops);

    assert_eq!(r.removed_songs, 2);
    let pl = &r.new_state["playlists"][0];
    assert_eq!(pl["songPaths"], json!(["b"]));
    let paths: Vec<&str> = pl["songs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["b"]);
}

#[test]
fn update_playlist_meta_只应用_patch_中出现的字段() {
    let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["a"], "cloudId": "c-1",
            "cloudCoverUrl": "http://old", "sourcePluginId": "p1",
        }] });
    let ops = json!([{
        "type": "update_playlist_meta", "cloudId": "c-1",
        "cloudCoverUrl": "http://new", "sourceUrl": "http://s",
    }]);

    let r = run(&st, ops);

    let pl = &r.new_state["playlists"][0];
    assert_eq!(pl["cloudCoverUrl"], "http://new");
    assert_eq!(pl["sourceUrl"], "http://s");
    assert_eq!(pl["sourcePluginId"], "p1");
    assert_eq!(pl["songPaths"], json!(["a"]));
}

#[test]
fn 混合_ops_顺序应用且相互独立() {
    let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": ["old"], "cloudId": "c-1" }] });
    let ops = json!([
        { "type": "update_playlist_meta", "cloudId": "c-1", "cloudCoverUrl": "http://cover" },
        { "type": "add_songs", "cloudId": "c-1", "songs": [{ "path": "lx://1" }] },
        { "type": "remove_songs", "cloudId": "c-1", "paths": ["old"] },
        { "type": "create_playlist", "playlist": { "id": "pl-2", "name": "新歌单", "cloudId": "c-2", "songs": [] } },
    ]);

    let r = run(&st, ops);

    assert_eq!(r.merged_playlists, 1);
    assert_eq!(r.created_playlists, 1);
    assert_eq!(r.removed_songs, 1);
    let pl1 = &r.new_state["playlists"][0];
    assert_eq!(pl1["songPaths"], json!(["lx://1"]));
    assert_eq!(pl1["cloudCoverUrl"], "http://cover");
    assert_eq!(r.new_state["playlists"][1]["isCloud"], true);
}

#[test]
fn 改名_lww_旧时间戳不覆盖本地新改名_新时间戳采纳云端() {
    // 云端 renamedAt < 本地 renamedAt：保留本地 name，仅云端新时间戳不生效
    let st = json!({ "playlists": [{
            "id": "pl-1", "name": "本地新名", "songPaths": [], "cloudId": "c-1", "renamedAt": 200,
        }] });
    let ops = json!([{
        "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端旧名", "renamedAt": 100,
    }]);
    let r = run(&st, ops);
    assert_eq!(r.new_state["playlists"][0]["name"], "本地新名");
    assert_eq!(r.new_state["playlists"][0]["renamedAt"], 200);

    // 云端 renamedAt >= 本地：采纳云端 name 与时间戳
    let ops2 = json!([{
        "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端新名", "renamedAt": 300,
    }]);
    let r2 = run(&st, ops2);
    assert_eq!(r2.new_state["playlists"][0]["name"], "云端新名");
    assert_eq!(r2.new_state["playlists"][0]["renamedAt"], 300);

    // 缺省 renamedAt 视为 0：本地已有改名不被覆盖
    let st3 = json!({ "playlists": [{ "id": "pl-1", "name": "本地名", "songPaths": [], "cloudId": "c-1", "renamedAt": 5 }] });
    let ops3 = json!([{ "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端名" }]);
    let r3 = run(&st3, ops3);
    assert_eq!(r3.new_state["playlists"][0]["name"], "本地名");
}

#[test]
fn create_playlist_云端墓碑展开并过滤_pendingDeleted() {
    let st = json!({
        "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": ["local//b.mp3"], "cloudId": "c-1" }],
        "library": [song("local//b.mp3", "Song B", "Artist", 180.0)],
        "pendingDeleted": { "c-1": ["C:/cloud/b.mp3"] },
    });
    let ops = json!([{
        "type": "create_playlist",
        "playlist": {
            "id": "pl-1", "name": "云端歌单", "cloudId": "c-1",
            "songs": [
                { "path": "C:/cloud/b.mp3", "title": "Song B", "artist": "Artist" },
                { "path": "C:/cloud/a.mp3", "title": "Song A", "artist": "Artist" },
            ],
            "deletedSongPaths": ["C:/cloud/b.mp3"],
        },
    }]);

    let r = run(&st, ops);

    // 墓碑按曲库匹配展开到本地路径 local//b.mp3，与 pendingDeleted 命中同一路径：
    // 既有 songPaths 中的 b.mp3 被墓碑过滤，可见云歌曲只剩 a
    assert_eq!(
        r.new_state["playlists"][0]["songPaths"],
        json!(["C:/cloud/a.mp3"])
    );
}

#[test]
fn 非法输入返回错误且未知_op_类型被忽略() {
    assert!(apply_sync_ops(&json!(null), &json!([])).is_err());
    assert!(apply_sync_ops(&json!({}), &json!({})).is_err());
    assert!(apply_sync_ops(&json!({ "playlists": "x" }), &json!([])).is_err());

    let st = json!({ "playlists": [] });
    let r = run(
        &st,
        json!([
            { "type": "future_op", "x": 1 },
            { "type": "create_playlist", "playlist": { "id": "pl-1", "name": "新歌单", "songs": [] } },
        ]),
    );
    assert_eq!(r.created_playlists, 1);
}
