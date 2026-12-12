use core::{fmt, num::NonZeroU32};

/// One instrument instance of a particular kind in a project.
///
/// Use a stable instrument kind for `K`. The human-facing name of a track or
/// preset can be edited independently. For example, `tb303.2` identifies
/// the second 303 issued in this project.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InstrumentId<K> {
    /// Canonical instrument kind, such as `tb303`.
    pub kind: K,
    number: NonZeroU32,
}

impl<K: Copy> InstrumentId<K> {
    /// Construct from an instrument kind and a saved one-based instance number.
    #[must_use]
    pub const fn new(kind: K, number: u32) -> Option<Self> {
        match NonZeroU32::new(number) {
            Some(number) => Some(Self::from_number(kind, number)),
            None => None,
        }
    }
}

impl<K> InstrumentId<K> {
    /// Pair a kind, including an owned name, with a validated serial.
    #[must_use]
    pub const fn from_number(kind: K, number: NonZeroU32) -> Self {
        Self { kind, number }
    }

    /// Change the representation of the kind without reallocating the serial.
    #[must_use]
    pub fn map_kind<T>(self, f: impl FnOnce(K) -> T) -> InstrumentId<T> {
        InstrumentId::from_number(f(self.kind), self.number)
    }

    /// Number allocated when this instrument was created.
    #[must_use]
    pub const fn number(&self) -> u32 {
        self.number.get()
    }
}

impl<'a> InstrumentId<&'a str> {
    /// Check the case-sensitive ASCII name of an addressable instrument kind.
    #[must_use]
    pub fn valid_kind(kind: &str) -> bool {
        let mut bytes = kind.bytes();
        bytes.next().is_some_and(|c| c.is_ascii_alphabetic())
            && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }

    /// Read a canonical instance ID such as `tb303.1`.
    #[must_use]
    pub fn parse(text: &'a str) -> Option<Self> {
        Self::from_parts(text.split_once('.')?)
    }

    /// Import a WGL `instance=` or saved project ID, including the old
    /// `tb303_1` spelling. Never apply this to aliases or cable endpoints.
    #[must_use]
    pub fn parse_saved(text: &'a str) -> Option<Self> {
        Self::from_parts(text.split_once('.').or_else(|| text.rsplit_once('_'))?)
    }

    fn from_parts((kind, serial): (&'a str, &str)) -> Option<Self> {
        if !Self::valid_kind(kind)
            || serial.starts_with('0')
            || !serial.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        Self::new(kind, serial.parse().ok()?)
    }
}

impl<K: fmt::Display> fmt::Display for InstrumentId<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.kind, self.number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_saved_id_fields_accept_the_old_separator() {
        let id = InstrumentId::new("super_saw", 21);
        assert_eq!(InstrumentId::parse("super_saw.21"), id);
        assert_eq!(InstrumentId::parse_saved("super_saw.21"), id);
        assert_eq!(InstrumentId::parse_saved("super_saw_21"), id);
        assert_eq!(InstrumentId::parse("super_saw_21"), None);
        assert_eq!(
            InstrumentId::parse("a_1.4294967295"),
            InstrumentId::new("a_1", u32::MAX)
        );
        for text in [
            "0.1",
            ".1",
            "tb303",
            "tb303.",
            "tb303.0",
            "tb303.01",
            "tb303.+1",
            "tb303.1.2",
            "tb303#1",
            "tb303.4294967296",
            "tb303_0",
            "tb303_01",
            "tb303_+1",
            "tb303_4294967296",
        ] {
            assert_eq!(InstrumentId::parse(text), None, "{text}");
            assert_eq!(InstrumentId::parse_saved(text), None, "{text}");
        }
    }
}
