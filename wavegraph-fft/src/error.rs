//! Shape errors are independent of the execution resource.
use core::{convert::Infallible, fmt};

/// A rejected transform request or an error from an injected backend.
///
/// Validation precedes the first kernel call. A backend error, in contrast,
/// may occur after execution has started. See each operation's retry contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransformError<E = Infallible> {
    /// The length does not satisfy the mathematical preconditions.
    InvalidLength,
    /// Input, output, plan or coefficient dimensions disagree.
    LengthMismatch,
    /// A nonempty batch ends partway through a transform.
    IncompleteBlock,
    /// The supplied workspace is too small.
    InsufficientScratch,
    /// The inner plan has the wrong sign.
    InvalidDirection,
    /// No implementation is available for the requested size.
    UnsupportedLength,
    /// A derived length or allocation size cannot be represented.
    SizeOverflow,
    /// An external execution resource failed.
    Backend(E),
}

impl<E: fmt::Display> fmt::Display for TransformError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLength => "invalid transform length",
            Self::LengthMismatch => "transform dimensions disagree",
            Self::IncompleteBlock => "incomplete transform block",
            Self::InsufficientScratch => "insufficient transform scratch",
            Self::InvalidDirection => "incorrect transform direction",
            Self::UnsupportedLength => "unsupported transform length",
            Self::SizeOverflow => "transform size overflow",
            Self::Backend(error) => return error.fmt(f),
        })
    }
}

impl<E: core::error::Error + 'static> core::error::Error for TransformError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Backend(error) => Some(error),
            _ => None,
        }
    }
}

impl<E> TransformError<E> {
    /// Convert an external failure while preserving validation errors.
    pub fn map_backend<U>(self, map: impl FnOnce(E) -> U) -> TransformError<U> {
        match self {
            Self::InvalidLength => TransformError::InvalidLength,
            Self::LengthMismatch => TransformError::LengthMismatch,
            Self::IncompleteBlock => TransformError::IncompleteBlock,
            Self::InsufficientScratch => TransformError::InsufficientScratch,
            Self::InvalidDirection => TransformError::InvalidDirection,
            Self::UnsupportedLength => TransformError::UnsupportedLength,
            Self::SizeOverflow => TransformError::SizeOverflow,
            Self::Backend(error) => TransformError::Backend(map(error)),
        }
    }
}
