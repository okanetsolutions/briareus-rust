//! Port of core/str.c: small string helpers shared by the core and the app. UTF-8 everywhere; UTF-16 only at the
//! Win32 edge.
//!
//! The C `Str` builder and allocation helpers (`xmalloc`, `xstrdup`, `xstrfmt`, ...) have no counterpart: `String`,
//! `format!` and ordinary ownership replace them. Functions that took a nullable `const char *` take `Option<&str>`
//! where NULL had its own meaning (`str_eq`, `str_ieq`), and `&str` otherwise, NULL reading as "".

/// ASCII whitespace as C's `isspace` sees it in the "C" locale: space, tab, LF, CR, form feed and vertical tab.
pub fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)
}

/// True for NULL and "".
pub fn empty(z: Option<&str>) -> bool {
    z.is_none_or(str::is_empty)
}

/// Strips ASCII whitespace at both ends.
pub fn trim(z: &str) -> &str {
    let b = z.as_bytes();
    let start = b.iter().position(|&c| !is_space(c)).unwrap_or(b.len());
    let end = b.iter().rposition(|&c| !is_space(c)).map_or(start, |i| i + 1);
    // Whitespace is ASCII, so both ends fall on character boundaries.
    &z[start..end.max(start)]
}

/// ASCII lowercase copy.
pub fn fold(z: &str) -> String {
    z.to_ascii_lowercase()
}

/// `strcmp` equality where NULL equals only NULL.
pub fn eq(a: Option<&str>, b: Option<&str>) -> bool {
    a == b
}

/// ASCII case-insensitive equality where NULL equals only NULL.
pub fn ieq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

pub fn has_prefix(z: &str, prefix: &str) -> bool {
    z.as_bytes().starts_with(prefix.as_bytes())
}

pub fn has_suffix(z: &str, suffix: &str) -> bool {
    z.as_bytes().ends_with(suffix.as_bytes())
}

/// Case-insensitive substring test for ASCII.
pub fn icontains(haystack: &str, needle: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return true;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Replaces every non-overlapping occurrence, left to right. An empty `from` changes nothing.
pub fn replace(z: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return z.to_string();
    }
    z.replace(from, to)
}

/// Capitalizes the first ASCII letter of a new copy (only when it is the first byte).
pub fn capitalized(z: &str) -> String {
    let mut c = z.to_string();
    if let Some(first) = c.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    c
}

/// Splits on a separator, keeping empty fields: "" is one empty field.
pub fn split(z: &str, sep: char) -> Vec<String> {
    z.split(sep).map(str::to_string).collect()
}

/// UTF-8 to NUL-terminated UTF-16 for a Win32 call.
pub fn utf8_to_wide(z: &str) -> Vec<u16> {
    z.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 from Win32 to UTF-8, up to the first NUL if there is one. Unpaired surrogates become U+FFFD.
pub fn wide_to_utf8(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// Reads a NUL-terminated UTF-16 string a Win32 call handed back.
///
/// # Safety
/// `p` must be null or point to a NUL-terminated UTF-16 string that stays valid for the call.
pub unsafe fn wide_ptr_to_utf8(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0usize;
    // SAFETY: the caller promises a NUL-terminated string.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        wide_to_utf8(std::slice::from_raw_parts(p, n))
    }
}

/// C's `printf("%.*g", precision, d)`, which Rust's formatting has no equivalent for: the shorter of fixed and
/// exponent notation for `precision` significant digits, trailing zeros removed, and a two-digit exponent at least.
pub fn format_g(d: f64, precision: usize) -> String {
    if d.is_nan() {
        return if d.is_sign_negative() { "-nan".into() } else { "nan".into() };
    }
    if d.is_infinite() {
        return if d < 0.0 { "-inf".into() } else { "inf".into() };
    }
    let p = precision.max(1);
    // The exponent after rounding to p significant digits decides the notation.
    let e_form = format!("{:.*e}", p - 1, d);
    let (mantissa, exp) = e_form.split_once('e').unwrap_or((&e_form, "0"));
    let x: i32 = exp.parse().unwrap_or(0);
    if x < -4 || x >= p as i32 {
        let m = strip_fraction_zeros(mantissa);
        let sign = if x < 0 { '-' } else { '+' };
        format!("{m}e{sign}{:02}", x.unsigned_abs())
    } else {
        let decimals = (p as i32 - 1 - x).max(0) as usize;
        strip_fraction_zeros(&format!("{d:.decimals$}")).to_string()
    }
}

fn strip_fraction_zeros(s: &str) -> &str {
    if !s.contains('.') {
        return s;
    }
    s.trim_end_matches('0').trim_end_matches('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_g_matches_printf() {
        assert_eq!(format_g(1e15, 17), "1000000000000000");
        assert_eq!(format_g(1e15, 1), "1e+15");
        assert_eq!(format_g(1e-7, 1), "1e-07");
        assert_eq!(format_g(0.1, 17), "0.10000000000000001");
        assert_eq!(format_g(1.5e300, 2), "1.5e+300");
        assert_eq!(format_g(123.456, 6), "123.456");
        assert_eq!(format_g(0.0001, 1), "0.0001");
        assert_eq!(format_g(100000.0, 6), "100000");
        assert_eq!(format_g(1000000.0, 6), "1e+06");
        assert_eq!(format_g(-2.25, 3), "-2.25");
    }
}
