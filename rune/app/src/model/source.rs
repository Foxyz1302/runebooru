//! Source selection: stored id, labels and the Booru kind for each backend.

use leafbooru_core::config::{SOURCE_FIXTURE, SOURCE_GELBOORU, SOURCE_SANKAKU};
use leafbooru_core::net_source::BooruKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceChoice {
    Fixture,
    Gelbooru,
    Sankaku,
}

impl SourceChoice {
    pub fn from_stored(value: &str) -> Self {
        match value {
            SOURCE_GELBOORU => Self::Gelbooru,
            SOURCE_SANKAKU => Self::Sankaku,
            _ => Self::Fixture,
        }
    }

    pub fn stored_id(self) -> &'static str {
        match self {
            Self::Fixture => SOURCE_FIXTURE,
            Self::Gelbooru => SOURCE_GELBOORU,
            Self::Sankaku => SOURCE_SANKAKU,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fixture => "Fixture",
            Self::Gelbooru => "Gelbooru",
            Self::Sankaku => "Sankaku",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Fixture => "Synthetic offline posts",
            Self::Gelbooru => "gelbooru.com",
            Self::Sankaku => "chan.sankakucomplex.com",
        }
    }

    pub fn is_http(self) -> bool {
        !matches!(self, Self::Fixture)
    }

    pub fn kind(self) -> Option<BooruKind> {
        match self {
            Self::Gelbooru => Some(BooruKind::Gelbooru),
            Self::Sankaku => Some(BooruKind::Sankaku),
            Self::Fixture => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ids_round_trip_through_settings() {
        for choice in [
            SourceChoice::Fixture,
            SourceChoice::Gelbooru,
            SourceChoice::Sankaku,
        ] {
            assert_eq!(SourceChoice::from_stored(choice.stored_id()), choice);
        }
    }
}
