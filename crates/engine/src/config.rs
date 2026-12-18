use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub type Config = HashMap<String, String>;

#[derive(Clone, Copy)]
pub enum CommentStyle {
    HashComment,
    CanvasScript,
}

pub fn read_config(path: &Path, style: CommentStyle) -> Result<Config> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("读取配置文件失败: {}", path.display()))?;
    let mut config = Config::new();

    for raw in text.lines() {
        let mut line = raw.trim_end_matches(['\r', '\n']).to_string();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }

        match style {
            CommentStyle::HashComment => {
                if !line.contains("=#") {
                    if let Some((head, _)) = line.split_once('#') {
                        line = head.to_string();
                    }
                }
            }
            CommentStyle::CanvasScript => {
                if let Some(pos) = whitespace_comment_pos(&line) {
                    line.truncate(pos);
                }
            }
        }

        line.retain(|c| !c.is_whitespace());
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = perl_assignment(&line) {
            config.insert(key.to_string(), value.to_string());
        }
    }

    Ok(config)
}

fn perl_assignment(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split('=');
    let key = parts.next()?;
    if key.is_empty() {
        return None;
    }
    let value = parts.next().unwrap_or("");
    Some((key, value))
}

fn whitespace_comment_pos(line: &str) -> Option<usize> {
    let mut prev_is_whitespace = false;
    for (idx, ch) in line.char_indices() {
        if ch == '#' && prev_is_whitespace {
            return Some(idx);
        }
        prev_is_whitespace = ch.is_whitespace();
    }
    None
}

pub fn get<'a>(config: &'a Config, key: &str) -> &'a str {
    config.get(key).map(String::as_str).unwrap_or("")
}

pub fn defined(config: &Config, key: &str) -> bool {
    config.get(key).is_some_and(|value| !value.is_empty())
}

pub fn f64_value(config: &Config, key: &str) -> f64 {
    get(config, key).parse::<f64>().unwrap_or(0.0)
}

pub fn usize_value(config: &Config, key: &str) -> usize {
    get(config, key).parse::<usize>().unwrap_or(0)
}

pub fn i64_value(config: &Config, key: &str) -> i64 {
    get(config, key).parse::<i64>().unwrap_or(0)
}

pub fn truthy(config: &Config, key: &str) -> bool {
    matches!(get(config, key), "1" | "true" | "yes" | "on")
}

pub fn read_num_map(path: &Path) -> Result<HashMap<usize, String>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("读取数字转换表失败: {}", path.display()))?;
    let mut nums = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((a, b)) = line.split_once('|') {
            if let Ok(n) = a.parse::<usize>() {
                nums.insert(n, b.to_string());
            }
        }
    }
    Ok(nums)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_comment_style_strips_hash_after_any_whitespace() {
        assert_eq!(whitespace_comment_pos("a=1 # comment"), Some(4));
        assert_eq!(whitespace_comment_pos("a=1\t# comment"), Some(4));
        assert_eq!(
            whitespace_comment_pos("color=#f5f5f5 # keep color"),
            Some(14)
        );
        assert_eq!(whitespace_comment_pos("color=#f5f5f5"), None);
    }

    #[test]
    fn assignment_split_matches_perl_first_two_fields() {
        assert_eq!(perl_assignment("key=value"), Some(("key", "value")));
        assert_eq!(perl_assignment("key="), Some(("key", "")));
        assert_eq!(perl_assignment("key=value=ignored"), Some(("key", "value")));
        assert_eq!(perl_assignment("key==ignored"), Some(("key", "")));
        assert_eq!(perl_assignment("bare"), Some(("bare", "")));
        assert_eq!(perl_assignment("=value"), None);
    }

    #[test]
    fn defined_matches_perl_defined_after_trailing_empty_split() {
        let mut config = Config::new();
        config.insert("present".to_string(), "0".to_string());
        config.insert("empty".to_string(), String::new());
        assert!(defined(&config, "present"));
        assert!(!defined(&config, "empty"));
        assert!(!defined(&config, "missing"));
    }

    #[test]
    fn truthy_only_accepts_known_true_values() {
        let mut config = Config::new();
        config.insert("a".to_string(), "1".to_string());
        config.insert("b".to_string(), "true".to_string());
        config.insert("c".to_string(), "yes".to_string());
        config.insert("d".to_string(), "on".to_string());
        config.insert("e".to_string(), "0".to_string());
        config.insert("f".to_string(), "false".to_string());
        config.insert("g".to_string(), String::new());
        assert!(truthy(&config, "a"));
        assert!(truthy(&config, "b"));
        assert!(truthy(&config, "c"));
        assert!(truthy(&config, "d"));
        assert!(!truthy(&config, "e"));
        assert!(!truthy(&config, "f"));
        assert!(!truthy(&config, "g"));
        assert!(!truthy(&config, "missing"));
    }
}
