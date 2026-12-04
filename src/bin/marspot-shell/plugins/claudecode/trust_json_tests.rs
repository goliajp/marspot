use super::*;

const DIR: &str = "/Users/ada/work/muji";

fn set(text: &str) -> String {
    let out = with_accepted(text, DIR).expect("shaped as claude writes it");
    let v = marspot_json::parse(&out).expect("still JSON");
    assert!(accepted(&v, DIR), "{out}");
    out
}

/// The one value changes; every byte around it stays.
#[test]
fn trust_json_flips_a_false_in_place() {
    let text = "{\n  \"numStartups\": 3,\n  \"projects\": {\n    \"/Users/ada/work/muji\": {\n      \"allowedTools\": [],\n      \"hasTrustDialogAccepted\": false,\n      \"x\": \"}{\\\"\"\n    }\n  },\n  \"userID\": \"abc\"\n}\n";
    let out = set(text);
    assert_eq!(out, text.replace("\"hasTrustDialogAccepted\": false", "\"hasTrustDialogAccepted\": true"));
}

#[test]
fn trust_json_adds_the_key_to_an_entry_without_it() {
    let text = "{\"projects\":{\"/Users/ada/work/muji\":{\"allowedTools\":[]}}}";
    assert_eq!(set(text), "{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true,\"allowedTools\":[]}}}");
}

#[test]
fn trust_json_adds_an_entry_and_a_projects_table() {
    let other = "{\"projects\":{\"/other\":{\"hasTrustDialogAccepted\":true}},\"a\":1}";
    assert_eq!(
        set(other),
        "{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true},\"/other\":{\"hasTrustDialogAccepted\":true}},\"a\":1}"
    );
    assert_eq!(set("{\"a\":[1,{\"b\":null}]}"), "{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true}},\"a\":[1,{\"b\":null}]}");
    assert_eq!(set("{ }"), "{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true}} }");
    assert_eq!(set("{\"projects\":{}}"), "{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true}}}");
}

/// A key written with an escape is the same key.
#[test]
fn trust_json_reads_escaped_keys() {
    let text = "{\"projects\":{\"\\/Users\\/ada\\/work\\/muji\":{\"hasTrustDialogAccepted\":false}}}";
    assert_eq!(set(text), text.replace("false", "true"));
}

#[test]
fn trust_json_leaves_other_shapes_alone() {
    for text in ["[]", "{\"projects\":[]}", "{\"projects\":{\"/Users/ada/work/muji\":true}}", "{\"projects\":", ""] {
        assert_eq!(with_accepted(text, DIR), None, "{text}");
    }
}

/// Only the folder's own record counts: not one above it, not a false.
#[test]
fn trust_json_accepted_is_the_folder_itself() {
    let v = marspot_json::parse("{\"projects\":{\"/Users/ada/work\":{\"hasTrustDialogAccepted\":true}}}").unwrap();
    assert!(!accepted(&v, DIR));
    let v = marspot_json::parse("{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":false}}}").unwrap();
    assert!(!accepted(&v, DIR));
    let v = marspot_json::parse("{\"projects\":{\"/Users/ada/work/muji\":{\"hasTrustDialogAccepted\":true}}}").unwrap();
    assert!(accepted(&v, DIR));
}
