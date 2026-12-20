use super::*;

#[test]
fn html_unescape_entities() {
    assert_eq!(
        html_unescape("a&amp;b&lt;c&gt;d&quot;e&#39;f&apos;g"),
        "a&b<c>d\"e'f'g"
    );
    // 与 Dart 逐段 replaceAll 一致：&amp; 先还原，&lt; 再还原。
    assert_eq!(html_unescape("&amp;lt;"), "<");
}

#[test]
fn acw_sc_v2_algorithm() {
    // 浏览器执行挑战页 JS 的实测样本（2026-10）。
    assert_eq!(
        acw_sc_v2("388CB9CA1F823E5E9B1E5115A727DB455AA936A0").as_deref(),
        Some("6ad54956f1916217a58daab9d554e2ccbc07a05c")
    );
    let challenge = format!(
        "<html><script>var arg1='A';{}</script>",
        "x".repeat(300) + "acw_sc__v2"
    );
    assert!(is_acw_challenge(&challenge));
    assert!(!is_acw_challenge("short"));
}

#[test]
fn extract_verify_file_sign_sample() {
    // 设备探针日志实拍验证页（2026-10，节选 data 行）。
    let page = r#"<script> $.ajax({ type : 'post', url : 'ajax.php',
            data : { 'file':'UDhWdV10U3cGIwZqB3xTfVN5A2JWb1NiASgGd11kVDdQN1Nh==','el':el,'sign':'AzIFZQ5qBWMFYFMzC2YCOwdvAjUHOQ==' },
            dataType : 'json' }); </script>"#;
    let (file, sign) = extract_verify_file_sign(page).unwrap();
    assert_eq!(file, "UDhWdV10U3cGIwZqB3xTfVN5A2JWb1NiASgGd11kVDdQN1Nh==");
    assert_eq!(sign, "AzIFZQ5qBWMFYFMzC2YCOwdvAjUHOQ==");
    // 非验证页返回 None。
    assert!(extract_verify_file_sign("<html>普通页</html>").is_none());
}

#[test]
fn headers_with_and_without_cookie() {
    let h = h_headers("ylogin=abc");
    assert_eq!(h[0].0, "User-Agent");
    assert_eq!(h[1].1, "https://pc.woozooo.com/");
    assert_eq!(h[2], ("Cookie".to_string(), "ylogin=abc".to_string()));
    assert_eq!(h_headers("").len(), 2);
}

#[test]
fn uid_vei_extracted_from_frame() {
    let body = "url : '/doupload.php?uid=5355434' data:{task:5, 'vei':'UFRRUwZUAQ0BA1NWAFo='}";
    let (uid, vei) = extract_uid_vei(body).unwrap();
    assert_eq!(uid, "5355434");
    assert_eq!(vei, "UFRRUwZUAQ0BA1NWAFo=");
    assert!(extract_uid_vei("no markers").is_none());
}

#[test]
fn lanzou_size_parsed() {
    assert_eq!(parse_lanzou_size("28.4 M"), 29779558);
    assert_eq!(parse_lanzou_size("3 KB"), 3072);
    assert_eq!(parse_lanzou_size("512 B"), 512);
    assert_eq!(parse_lanzou_size("1 G"), 1073741824);
    assert_eq!(parse_lanzou_size("bad"), 0);
    assert_eq!(parse_lanzou_size(""), 0);
}

#[test]
fn meta_page_size_parsed() {
    // Server lanzou_page_size 语义对照（g/k/其余=M；B 也按 M 计——
    // 逐行对齐不修正）。
    let html = "<meta name=\"description\" content=\"文件大小：18.3 M\">";
    assert_eq!(parse_meta_page_size(html), Some(19188940));
    assert_eq!(
        parse_meta_page_size("文件大小:2.5 G"),
        Some((2.5 * 1024.0 * 1024.0 * 1024.0) as i64)
    );
    assert_eq!(parse_meta_page_size("文件大小：800 K"), Some(819200));
    assert_eq!(parse_meta_page_size("文件大小：512 B"), Some(536870912));
    assert_eq!(parse_meta_page_size("文件大小：0 M"), None);
    assert_eq!(parse_meta_page_size("没有大小标注"), None);
}

#[test]
fn iframe_sub_links_filtered() {
    let page = concat!(
        "<iframe src=\"https://sub.lanzouw.com/file123.html\"></iframe>\n",
        "<iframe src=\"//other.lanzoue.com/file456.htm\"></iframe>\n",
        "<iframe src=\"https://ads.example.com/frame.htm\"></iframe>\n",
        "<iframe src='/single.html'></iframe>",
    );
    assert_eq!(
        iframe_sub_links(page),
        vec![
            "https://sub.lanzouw.com/file123.html".to_string(),
            "https://other.lanzoue.com/file456.htm".to_string(),
        ]
    );
}

#[test]
fn share_sign_file_id_extracted() {
    let page = concat!(
        "var isngis = '';\n",
        "var isngis = 'CG5WaA08UmMIAQQ7BjYFOVQ9BDNQOwc2';\n",
        "url : 'https://apifile.woozooo.com/ajaxfile.php?file=324374513'",
    );
    assert_eq!(
        extract_share_sign(page),
        Some("CG5WaA08UmMIAQQ7BjYFOVQ9BDNQOwc2")
    );
    assert_eq!(extract_share_file_id(page), Some("324374513"));
    // 空声明不匹配（长度 <20）。
    assert!(extract_share_sign("var isngis = '';").is_none());
    assert!(extract_share_file_id("no marker").is_none());
}

#[test]
fn page_title_strips_suffix() {
    assert_eq!(
        page_title("<html><title>Gray - 蓝奏云</title>"),
        Some("Gray".to_string())
    );
    assert_eq!(
        page_title("<TITLE>test&amp;demo</TITLE>"),
        Some("test&demo".to_string())
    );
    assert_eq!(page_title("<title>   </title>"), None);
    assert_eq!(page_title("no title"), None);
}

#[test]
fn audio_ext_filter() {
    assert!(audio_ext_ok("a.MP3"));
    assert!(audio_ext_ok("b.flac"));
    assert!(!audio_ext_ok("c.txt"));
    assert!(!audio_ext_ok("nodot"));
    assert!(!audio_ext_ok("d."));
}

#[test]
fn redirect_resolution_and_host() {
    assert_eq!(
        resolve_url("https://a.com/x/y", "https://b.com/z"),
        "https://b.com/z"
    );
    assert_eq!(
        resolve_url("https://a.com/x/y", "//b.com/z"),
        "https://b.com/z"
    );
    assert_eq!(
        resolve_url("https://a.com/x/y", "/top"),
        "https://a.com/top"
    );
    assert_eq!(
        resolve_url("https://a.com/x/y?k=1", "c.mp3"),
        "https://a.com/x/c.mp3"
    );
    assert_eq!(resolve_url("https://a.com", "c"), "https://a.com/c");
}
