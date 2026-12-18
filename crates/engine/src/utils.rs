use std::path::{Path, PathBuf};

pub fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

pub fn fmt_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded.fract().abs() < 0.0001 {
        format!("{}", rounded as i64)
    } else {
        let mut text = format!("{rounded:.3}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_path_absolute_passthrough() {
        let abs = Path::new("/usr/lib/foo");
        assert_eq!(resolve_path(Path::new("/base"), abs), abs);
    }

    #[test]
    fn resolve_path_relative_joined() {
        assert_eq!(
            resolve_path(Path::new("/base"), Path::new("fonts/test.ttf")),
            PathBuf::from("/base/fonts/test.ttf")
        );
    }

    #[test]
    fn fmt_number_integer() {
        assert_eq!(fmt_number(100.0), "100");
    }

    #[test]
    fn fmt_number_decimal() {
        assert_eq!(fmt_number(123.456789), "123.457");
    }

    #[test]
    fn fmt_number_trailing_zeros_stripped() {
        assert_eq!(fmt_number(1.500), "1.5");
    }

    #[test]
    fn fmt_number_non_finite() {
        assert_eq!(fmt_number(f64::NAN), "0");
        assert_eq!(fmt_number(f64::INFINITY), "0");
    }
}
