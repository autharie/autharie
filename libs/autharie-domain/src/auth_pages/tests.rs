use serde_json::{Value, json};

use super::*;

fn node(id: &str) -> Value {
    json!({ "id": id, "type": "text", "p": {} })
}

fn document(tree: Value) -> Value {
    json!({ "va": "center", "tree": tree })
}

fn refused(value: Value) -> String {
    PageDocument::parse(&value)
        .expect_err("refused")
        .to_string()
}

fn with_prop(key: &str, value: Value) -> Value {
    document(json!([{ "id": "a", "type": "text", "p": { key: value } }]))
}

fn nested(levels: usize) -> Value {
    let mut tree = json!([{ "id": format!("n{levels}"), "type": "container", "p": {} }]);
    for level in (1..levels).rev() {
        tree = json!([{ "id": format!("n{level}"), "type": "container", "p": {}, "c": tree }]);
    }
    document(tree)
}

#[test]
fn spec_auth_pages_1_a_valid_document_comes_back_as_it_was() {
    let value = json!({
        "va": "top",
        "tree": [{
            "id": "root",
            "type": "card",
            "content": "hi\n\tthere",
            "p": { "gap": 8, "bg": "#fff", "list": ["a", "b"], "href": "/x", "maxw": 1.5 },
            "c": [{ "id": "child", "type": "button", "p": { "src": "https://ok" }, "c": [] }]
        }]
    });

    assert_eq!(PageDocument::parse(&value).unwrap().to_value(), value);
}

#[test]
fn spec_auth_pages_2_unknown_fields_are_refused_at_every_level() {
    let mut top = document(json!([]));
    top["x"] = json!(1);
    assert_eq!(refused(top), "document has an unknown field 'x'");

    let mut first = node("a");
    first["x"] = json!(1);
    assert_eq!(
        refused(document(json!([first]))),
        "tree[0] has an unknown field 'x'"
    );

    let mut child = node("b");
    child["x"] = json!(1);
    let mut parent = node("a");
    parent["c"] = json!([node("z"), child]);
    assert_eq!(
        refused(document(json!([parent]))),
        "tree[0].c[1] has an unknown field 'x'"
    );

    assert_eq!(
        refused(with_prop("nope", json!(1))),
        "tree[0].p has an unknown prop 'nope'"
    );
}

#[test]
fn spec_auth_pages_3_va_is_center_or_top() {
    assert!(PageDocument::parse(&json!({ "va": "top", "tree": [] })).is_ok());
    for va in [json!("bottom"), json!(1), json!(null)] {
        assert_eq!(
            refused(json!({ "va": va, "tree": [] })),
            "va is not 'center' or 'top'"
        );
    }
    assert_eq!(refused(json!({ "tree": [] })), "va is required");
    assert_eq!(refused(json!({ "va": "top" })), "tree is required");
    assert_eq!(
        refused(json!({ "va": "top", "tree": {} })),
        "tree is not an array"
    );
    assert_eq!(refused(json!([])), "document is not an object");
}

#[test]
fn spec_auth_pages_4_an_id_is_1_to_64_of_letters_digits_underscore_dash() {
    for id in ["a", "A_b-9", &"a".repeat(64)] {
        assert!(PageDocument::parse(&document(json!([node(id)]))).is_ok());
    }
    for id in ["", "a b", "é", "a.b", &"a".repeat(65)] {
        assert_eq!(
            refused(document(json!([node(id)]))),
            "tree[0].id is not 1 to 64 characters of A-Z, a-z, 0-9, _ or -"
        );
    }
    assert_eq!(
        refused(document(json!([{ "type": "text", "p": {} }]))),
        "tree[0].id is required"
    );
    assert_eq!(
        refused(document(json!([{ "id": 1, "type": "text", "p": {} }]))),
        "tree[0].id is not a string"
    );
}

#[test]
fn spec_auth_pages_5_a_duplicate_id_is_refused_wherever_it_is() {
    let mut parent = node("a");
    parent["c"] = json!([node("a")]);

    assert_eq!(
        refused(document(json!([parent]))),
        "tree[0].c[0].id 'a' is already used in the document"
    );
    assert_eq!(
        refused(document(json!([node("a"), node("a")]))),
        "tree[1].id 'a' is already used in the document"
    );
}

#[test]
fn spec_auth_pages_6_a_type_is_one_of_the_console_block_types() {
    for block in BLOCK_TYPES {
        let value = document(json!([{ "id": "a", "type": block, "p": {} }]));
        assert!(PageDocument::parse(&value).is_ok(), "{block}");
    }
    assert_eq!(BLOCK_TYPES.len(), 37);
    assert_eq!(
        refused(document(json!([{ "id": "a", "type": "script", "p": {} }]))),
        "tree[0].type 'script' is not a known block type"
    );
    assert_eq!(
        refused(document(json!([{ "id": "a", "p": {} }]))),
        "tree[0].type is required"
    );
    assert_eq!(
        refused(document(json!([{ "id": "a", "type": 3, "p": {} }]))),
        "tree[0].type is not a string"
    );
}

#[test]
fn spec_auth_pages_7_content_is_2000_characters_without_control_characters() {
    let with = |content: Value| {
        document(json!([{ "id": "a", "type": "text", "content": content, "p": {} }]))
    };

    assert!(PageDocument::parse(&with(json!("é".repeat(2000)))).is_ok());
    assert!(PageDocument::parse(&with(json!("a\nb\tc"))).is_ok());
    assert_eq!(
        refused(with(json!("é".repeat(2001)))),
        "tree[0].content is longer than 2000 characters"
    );
    for bad in ["a\u{0}b", "a\rb", "a\u{7}", "a\u{1b}[0m", "a\u{85}b"] {
        assert_eq!(
            refused(with(json!(bad))),
            "tree[0].content holds a control character"
        );
    }
    assert_eq!(refused(with(json!(3))), "tree[0].content is not a string");
}

#[test]
fn spec_auth_pages_8_p_holds_at_most_40_props() {
    let mut full = serde_json::Map::new();
    for key in PROP_KEYS {
        let value = if URL_LIKE.contains(key) {
            json!("/x")
        } else {
            json!(1)
        };
        full.insert((*key).to_string(), value);
    }
    assert!(
        PageDocument::parse(&document(json!([{ "id": "a", "type": "text", "p": full }]))).is_ok()
    );

    let mut many = serde_json::Map::new();
    for index in 0..41 {
        many.insert(format!("k{index}"), json!(1));
    }
    assert_eq!(
        refused(document(json!([{ "id": "a", "type": "text", "p": many }]))),
        "tree[0].p holds more than 40 props"
    );
    assert_eq!(
        refused(document(json!([{ "id": "a", "type": "text" }]))),
        "tree[0].p is required"
    );
    assert_eq!(
        refused(document(json!([{ "id": "a", "type": "text", "p": [] }]))),
        "tree[0].p is not an object"
    );
}

#[test]
fn spec_auth_pages_9_every_console_prop_key_is_allowed() {
    assert_eq!(PROP_KEYS.len(), 26);
    for key in PROP_KEYS {
        let value = if URL_LIKE.contains(key) {
            json!("/x")
        } else {
            json!(1)
        };
        assert!(PageDocument::parse(&with_prop(key, value)).is_ok(), "{key}");
    }
    assert_eq!(
        refused(with_prop("onclick", json!("x"))),
        "tree[0].p has an unknown prop 'onclick'"
    );
}

const URL_LIKE: [&str; 2] = ["href", "src"];

#[test]
fn spec_auth_pages_10_a_prop_is_a_string_a_finite_number_or_a_list_of_strings() {
    assert!(PageDocument::parse(&with_prop("bg", json!("x"))).is_ok());
    assert!(PageDocument::parse(&with_prop("gap", json!(-2.5))).is_ok());
    assert!(PageDocument::parse(&with_prop("list", json!(["a"]))).is_ok());
    assert!(PageDocument::parse(&with_prop("list", json!([]))).is_ok());

    for bad in [json!({ "a": 1 }), json!(null), json!(true)] {
        assert_eq!(
            refused(with_prop("bg", bad)),
            "tree[0].p.bg is not a string, a number or an array of strings"
        );
    }
    assert_eq!(
        refused(with_prop("list", json!([1]))),
        "tree[0].p.list[0] is not a string"
    );
    assert_eq!(
        refused(with_prop("list", json!([["a"]]))),
        "tree[0].p.list[0] is not a string"
    );
}

#[test]
fn spec_auth_pages_11_string_and_list_limits() {
    assert!(PageDocument::parse(&with_prop("bg", json!("é".repeat(500)))).is_ok());
    assert_eq!(
        refused(with_prop("bg", json!("é".repeat(501)))),
        "tree[0].p.bg is longer than 500 characters"
    );

    let fifty: Vec<String> = (0..50).map(|n| n.to_string()).collect();
    assert!(PageDocument::parse(&with_prop("list", json!(fifty))).is_ok());
    let fifty_one: Vec<String> = (0..51).map(|n| n.to_string()).collect();
    assert_eq!(
        refused(with_prop("list", json!(fifty_one))),
        "tree[0].p.list holds more than 50 items"
    );

    assert!(PageDocument::parse(&with_prop("list", json!(["é".repeat(200)]))).is_ok());
    assert_eq!(
        refused(with_prop("list", json!(["ok", "é".repeat(201)]))),
        "tree[0].p.list[1] is longer than 200 characters"
    );
}

#[test]
fn spec_auth_pages_11_prop_strings_and_list_items_hold_no_control_character() {
    assert_eq!(
        refused(with_prop("alt", json!("x\u{0}"))),
        "tree[0].p.alt holds a control character"
    );
    assert_eq!(
        refused(with_prop("list", json!(["ok", "a\nb"]))),
        "tree[0].p.list[1] holds a control character"
    );
    assert_eq!(
        refused(with_prop("href", json!("https://a\nb"))),
        "tree[0].p.href holds a control character"
    );
}

#[test]
fn spec_auth_pages_12_href_and_src_are_https_urls_or_paths() {
    for key in ["href", "src"] {
        for good in [
            "https://ok",
            "https://example.com/a?b=c#d",
            "/path",
            "/",
            "/a/b?c=d",
        ] {
            assert!(
                PageDocument::parse(&with_prop(key, json!(good))).is_ok(),
                "{key} {good}"
            );
        }
        for bad in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,x",
            "http://example.com",
            "//evil.com",
            "/\\evil.com",
            "https://",
            "https:///x",
            "https://a b",
            "ftp://x",
            "relative",
            "",
            " /x",
            "mailto:a@b.c",
        ] {
            assert_eq!(
                refused(with_prop(key, json!(bad))),
                format!("tree[0].p.{key} is not an https URL or a path"),
                "{key} {bad:?}"
            );
        }
        for bad in [json!(3), json!(["/x"]), json!(null)] {
            assert_eq!(
                refused(with_prop(key, bad)),
                format!("tree[0].p.{key} is not an https URL or a path")
            );
        }
    }
}

#[test]
fn spec_auth_pages_13_the_error_names_the_nested_path() {
    let value = document(json!([
        { "id": "a", "type": "container", "p": {}, "c": [
            { "id": "b", "type": "text", "p": {} },
            { "id": "c", "type": "text", "p": {} },
            { "id": "d", "type": "button", "p": { "href": "javascript:x" } }
        ]}
    ]));

    assert_eq!(
        refused(value),
        "tree[0].c[2].p.href is not an https URL or a path"
    );
}

#[test]
fn spec_auth_pages_14_a_document_holds_at_most_400_nodes() {
    let tree = |count: usize| {
        document(Value::Array(
            (0..count).map(|n| node(&format!("n{n}"))).collect(),
        ))
    };

    assert!(PageDocument::parse(&tree(400)).is_ok());
    assert_eq!(
        refused(tree(401)),
        "tree[400] is beyond the 400 nodes a document may hold"
    );
}

#[test]
fn spec_auth_pages_15_a_document_is_at_most_12_levels_deep() {
    assert!(PageDocument::parse(&nested(12)).is_ok());
    let message = refused(nested(13));
    assert!(
        message.ends_with("is nested deeper than 12 levels"),
        "{message}"
    );
    assert!(message.starts_with("tree[0].c[0]"), "{message}");
}

#[test]
fn spec_auth_pages_16_children_are_an_array_of_nodes() {
    assert_eq!(
        refused(document(
            json!([{ "id": "a", "type": "text", "p": {}, "c": {} }])
        )),
        "tree[0].c is not an array"
    );
    assert_eq!(refused(document(json!([3]))), "tree[0] is not an object");
}

#[test]
fn spec_auth_pages_17_the_page_type_is_one_of_fourteen() {
    let expected = [
        "login",
        "register",
        "totp",
        "forgot_password",
        "reset_password",
        "magic_link_request",
        "magic_link_verify",
        "verify_email",
        "email_verified",
        "totp_setup",
        "device_verify",
        "device_verified",
        "consent",
        "account_chooser",
    ];

    assert_eq!(PAGE_TYPES.len(), expected.len());
    for name in expected {
        let page_type = PageType::parse(name).expect(name);
        assert_eq!(page_type.as_str(), name);
        assert_eq!(serde_json::to_value(page_type).unwrap(), json!(name));
    }
    for bad in ["", "Login", "other", "login ", "totp-setup"] {
        assert!(PageType::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn spec_auth_pages_18_a_version_is_a_positive_integer() {
    let body = |version: Value| {
        PageSave::from_body(
            json!({ "document": { "va": "top", "tree": [] }, "version": version })
                .to_string()
                .as_bytes(),
        )
    };

    assert_eq!(body(json!(1)).unwrap().version.unwrap().get(), 1);
    assert_eq!(body(json!(41)).unwrap().version.unwrap().get(), 41);
    assert!(body(json!(null)).unwrap().version.is_none());
    for bad in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!("1"),
        json!(true),
        json!(u64::MAX),
    ] {
        assert!(body(bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(
        PageSave::from_body(br#"{"document":{"va":"top","tree":[]}}"#)
            .unwrap()
            .version,
        None
    );
}

#[test]
fn spec_auth_pages_19_the_body_has_a_document_and_nothing_else_but_a_version() {
    for (body, message) in [
        (r#"{}"#, "document is required"),
        (r#"[]"#, "the body is not an object"),
        (
            r#"{"document":{"va":"top","tree":[]},"x":1}"#,
            "the body has an unknown field 'x'",
        ),
        (
            r#"{"document":{"va":"nope","tree":[]}}"#,
            "va is not 'center' or 'top'",
        ),
    ] {
        assert_eq!(
            PageSave::from_body(body.as_bytes())
                .unwrap_err()
                .to_string(),
            message
        );
    }
    assert!(
        PageSave::from_body(b"{not json")
            .unwrap_err()
            .to_string()
            .starts_with("the body is not valid JSON")
    );
}

#[test]
fn spec_auth_pages_20_a_body_is_at_most_128_kib() {
    let padding = " ".repeat(MAX_BODY_BYTES - r#"{"document":{"va":"top","tree":[]}}"#.len());
    let at_limit = format!(r#"{{"document":{{"va":"top","tree":[]}}}}{padding}"#);
    assert_eq!(at_limit.len(), MAX_BODY_BYTES);
    assert!(PageSave::from_body(at_limit.as_bytes()).is_ok());

    let over = format!("{at_limit} ");
    assert_eq!(
        PageSave::from_body(over.as_bytes())
            .unwrap_err()
            .to_string(),
        "the body is larger than 128 KiB"
    );
}

#[test]
fn spec_auth_pages_21_a_numeric_prop_is_kept_as_received() {
    let value = with_prop("gap", json!(12));
    let document = PageDocument::parse(&value).unwrap();

    assert_eq!(document.to_value(), value);
    assert_eq!(
        PageDocument::parse(&with_prop("gap", json!(1e300)))
            .unwrap()
            .to_value(),
        with_prop("gap", json!(1e300))
    );
}
