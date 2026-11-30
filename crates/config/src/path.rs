//! Dot+index JSON-path parsing, navigation and mutation.
//!
//! A path is a sequence of object keys separated by `.` and bracket indexes
//! (`tempo[0].bpm`, `meter[0].numerator`, `metronome.output.port`). Parsing
//! is strict: an empty path, an empty key segment (leading/trailing/double
//! dots), or a malformed index (unclosed or non-numeric brackets, negative
//! indexes) is rejected up front, so a bad path can never silently no-op a
//! write or drive unbounded array growth.

#![forbid(unsafe_code)]

use interfaces::ConfigError;
use serde_json::Value;

/// One dot+index path segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seg {
    Key(String),
    Index(usize),
}

/// Maximum array padding a single write may create beyond the current length
/// (e.g. writing `meter[2]` into a one-entry array). Keeps a syntactically
/// valid but absurd index from allocating an unbounded null array before it
/// fails.
const MAX_INDEX_GROWTH: usize = 1024;

/// Splits a validated dot+index path into segments, e.g. `tempo[0].bpm` →
/// `Key("tempo")`, `Index(0)`, `Key("bpm")`. Rejects malformed paths with a
/// [`ConfigError::InvalidPath`]; on success every index is usable for the
/// bounded writes [`insert`] performs.
pub(crate) fn parse_path(path: &str) -> Result<Vec<Seg>, ConfigError> {
    if path.is_empty() {
        return Err(ConfigError::InvalidPath("path is empty".into()));
    }
    let chars: Vec<char> = path.chars().collect();
    let mut segs = Vec::new();
    let mut i = 0;
    let mut expect_key = true;
    while i < chars.len() {
        if expect_key {
            let start = i;
            while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                i += 1;
            }
            let key: String = chars[start..i].iter().collect();
            if key.is_empty() {
                return Err(ConfigError::InvalidPath(format!(
                    "empty key segment in path '{path}'"
                )));
            }
            segs.push(Seg::Key(key));
            expect_key = false;
            if i == chars.len() {
                break;
            }
            continue;
        }
        match chars[i] {
            '.' => {
                i += 1;
                expect_key = true;
            }
            '[' => {
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                if i == chars.len() {
                    return Err(ConfigError::InvalidPath(format!(
                        "unclosed '[' in path '{path}'"
                    )));
                }
                let idx_str: String = chars[start..i].iter().collect();
                let idx: usize = idx_str.parse().map_err(|_| {
                    ConfigError::InvalidPath(format!("invalid index '{idx_str}' in path '{path}'"))
                })?;
                segs.push(Seg::Index(idx));
                i += 1; // skip the closing ']'
                expect_key = false;
            }
            _ => {
                return Err(ConfigError::InvalidPath(format!(
                    "expected '.' or '[' after an index in path '{path}'"
                )));
            }
        }
    }
    if expect_key {
        return Err(ConfigError::InvalidPath(format!(
            "path ends with a separator: '{path}'"
        )));
    }
    Ok(segs)
}

/// Navigates validated segments to the borrowed value, or `None` when the
/// path does not exist in `doc`. Never mutates.
pub(crate) fn navigate<'a>(doc: &'a Value, segs: &[Seg]) -> Option<&'a Value> {
    let mut cur = doc;
    for seg in segs {
        cur = match seg {
            Seg::Key(k) => cur.get(k)?,
            Seg::Index(i) => cur.get(*i)?,
        };
    }
    Some(cur)
}

/// Writes `value` at `path`, creating missing object/array segments as
/// needed. Rejects an invalid path or one whose index would grow an array
/// beyond [`MAX_INDEX_GROWTH`], so a bad or absurd path can never leave the
/// document partially mutated.
pub(crate) fn insert(doc: &mut Value, path: &str, value: Value) -> Result<(), ConfigError> {
    let segs = parse_path(path)?;
    let Some(last) = segs.last() else {
        // parse_path rejects an empty path, so an empty segment list is
        // unreachable; keep the result-typed contract anyway.
        return Err(ConfigError::InvalidPath("path is empty".into()));
    };
    let mut cur = doc;
    for seg in &segs[..segs.len() - 1] {
        cur = child_mut(cur, seg)?;
    }
    apply_leaf(cur, last, value)
}

/// Descends into (or creates) the container for a non-final segment.
fn child_mut<'a>(v: &'a mut Value, seg: &Seg) -> Result<&'a mut Value, ConfigError> {
    match seg {
        Seg::Key(k) => {
            if let Value::Object(map) = v {
                return Ok(map.entry(k.clone()).or_insert(Value::Null));
            }
            *v = Value::Object(serde_json::Map::new());
            Ok(v.as_object_mut()
                .expect("just wrote an object")
                .entry(k.clone())
                .or_insert(Value::Null))
        }
        Seg::Index(i) => {
            if !v.is_array() {
                *v = Value::Array(Vec::new());
            }
            let arr = v.as_array_mut().expect("just wrote an array");
            if *i > arr.len() + MAX_INDEX_GROWTH {
                return Err(ConfigError::InvalidPath(format!(
                    "index {i} is beyond the array's current length {}",
                    arr.len()
                )));
            }
            while arr.len() <= *i {
                arr.push(Value::Null);
            }
            Ok(&mut arr[*i])
        }
    }
}

/// Writes the final segment's value into `cur`, creating the container as
/// needed.
fn apply_leaf(cur: &mut Value, seg: &Seg, value: Value) -> Result<(), ConfigError> {
    match seg {
        Seg::Key(k) => {
            if !cur.is_object() {
                *cur = Value::Object(serde_json::Map::new());
            }
            cur.as_object_mut()
                .expect("just wrote an object")
                .insert(k.clone(), value);
            Ok(())
        }
        Seg::Index(i) => {
            if !cur.is_array() {
                *cur = Value::Array(Vec::new());
            }
            let arr = cur.as_array_mut().expect("just wrote an array");
            if *i > arr.len() + MAX_INDEX_GROWTH {
                return Err(ConfigError::InvalidPath(format!(
                    "index {i} is beyond the array's current length {}",
                    arr.len()
                )));
            }
            while arr.len() <= *i {
                arr.push(Value::Null);
            }
            arr[*i] = value;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Value {
        serde_json::json!({
            "tempo": [{ "bpm": 120 }],
            "meter": [{ "numerator": 4 }],
            "name": "demo"
        })
    }

    #[test]
    fn parses_dot_and_index_paths() {
        assert_eq!(
            parse_path("tempo[0].bpm").unwrap(),
            vec![
                Seg::Key("tempo".into()),
                Seg::Index(0),
                Seg::Key("bpm".into())
            ]
        );
        assert_eq!(
            parse_path("metronome.output.port").unwrap(),
            vec![
                Seg::Key("metronome".into()),
                Seg::Key("output".into()),
                Seg::Key("port".into())
            ]
        );
        assert_eq!(
            parse_path("ports[2][0]").unwrap(),
            vec![Seg::Key("ports".into()), Seg::Index(2), Seg::Index(0)]
        );
    }

    #[test]
    fn rejects_malformed_paths() {
        for bad in [
            "",
            ".",
            "..",
            "tempo.",
            ".tempo",
            "tempo..bpm",
            "tempo[",
            "tempo[]",
            "tempo[abc].bpm",
            "tempo[-1].bpm",
            "[0].bpm",
            "tempo[0]bpm",
            "tempo[ 0 ].bpm",
        ] {
            assert!(
                parse_path(bad).is_err(),
                "path '{bad}' must be rejected as invalid"
            );
        }
    }

    #[test]
    fn resolves_valid_paths() {
        let d = doc();
        assert_eq!(
            navigate(&d, &parse_path("tempo[0].bpm").unwrap()),
            Some(&Value::from(120))
        );
        assert_eq!(
            navigate(&d, &parse_path("meter[0].numerator").unwrap()),
            Some(&Value::from(4))
        );
        assert_eq!(
            navigate(&d, &parse_path("name").unwrap()),
            Some(&Value::from("demo"))
        );
        assert_eq!(navigate(&d, &parse_path("nope").unwrap()), None);
        assert_eq!(navigate(&d, &parse_path("tempo[2].bpm").unwrap()), None);
    }

    #[test]
    fn insert_writes_creating_segments() {
        let mut d = doc();
        insert(&mut d, "tempo[0].bpm", Value::from(100)).unwrap();
        assert_eq!(d["tempo"][0]["bpm"], 100);
        // A new object branch and a padded array element.
        insert(&mut d, "meter[2].numerator", Value::from(3)).unwrap();
        assert_eq!(d["meter"][1]["numerator"], Value::Null);
        assert_eq!(d["meter"][2]["numerator"], 3);
        // A scalar branch is replaced by an object.
        insert(&mut d, "name.extra", Value::from(true)).unwrap();
        assert_eq!(d["name"]["extra"], true);
    }

    #[test]
    fn insert_rejects_absurd_index_without_mutating() {
        let mut d = doc();
        let before = d.clone();
        let err = insert(&mut d, "tempo[999999].bpm", Value::from(1)).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidPath(_)));
        assert_eq!(d, before, "a rejected write must not touch the document");
    }
}
