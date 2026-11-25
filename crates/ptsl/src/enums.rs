//! Enum handling that tolerates renamed values.
//!
//! Pro Tools 2025.06 renamed most enum values (`TS_TransportRecording` →
//! `TState_TransportRecording`, `GetTrackList` → `CId_GetTrackList`, …) while keeping the
//! numbers. prost generates one Rust variant per number, so names are resolved through
//! `ENUM_ALIASES`, a table that build.rs extracts from the proto with every alias in it.

use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::pb;

include!(concat!(env!("OUT_DIR"), "/enum_aliases.rs"));

/// Spellings that real hosts send but the proto does not declare:
/// `(enum, spelling from the host, name declared in the proto)`.
const HOST_ALIASES: &[(&str, &str, &str)] = &[
    // Pro Tools 2025.06 returns a bare "None" for track attributes in GetTrackList.
    ("TrackAttributeState", "None", "TAState_None"),
];

/// Number of the value called `value_name` in proto enum `enum_name`, under any alias
/// (including the spellings in [`HOST_ALIASES`]).
pub fn value_of(enum_name: &str, value_name: &str) -> Option<i32> {
    let declared = |name: &str| {
        ENUM_ALIASES
            .binary_search_by(|(e, v, _, _)| (*e, *v).cmp(&(enum_name, name)))
            .ok()
            .map(|i| ENUM_ALIASES[i].2)
    };
    declared(value_name).or_else(|| {
        HOST_ALIASES
            .iter()
            .find(|(e, v, _)| *e == enum_name && *v == value_name)
            .and_then(|(_, _, target)| declared(target))
    })
}

/// All names (aliases) of `number` in proto enum `enum_name`, in declaration order
/// (the pre-2025.06 spelling first, the current one last).
pub fn names_of(enum_name: &str, number: i32) -> Vec<&'static str> {
    let mut names: Vec<_> = ENUM_ALIASES
        .iter()
        .filter(|(e, _, n, _)| *e == enum_name && *n == number)
        .map(|(_, v, _, i)| (*i, *v))
        .collect();
    names.sort_unstable();
    names.into_iter().map(|(_, v)| v).collect()
}

/// All `(name, number)` pairs of proto enum `enum_name`.
pub fn values_of(enum_name: &str) -> impl Iterator<Item = (&'static str, i32)> + '_ {
    ENUM_ALIASES
        .iter()
        .filter(move |(e, _, _, _)| *e == enum_name)
        .map(|(_, v, n, _)| (*v, *n))
}

/// A generated proto enum usable in [`EnumValue`].
pub trait ProtoEnum: Copy + Eq + fmt::Debug + TryFrom<i32> + Into<i32> {
    /// Enum name in the proto file.
    const PROTO_NAME: &'static str;
    /// First-declared name of the value. For renamed values this is the pre-2025.06
    /// spelling, which every supported host understands, so it is what requests use.
    fn proto_str_name(self) -> &'static str;
}

macro_rules! proto_enum {
    ($($t:ident),* $(,)?) => {
        $(impl ProtoEnum for pb::$t {
            const PROTO_NAME: &'static str = stringify!($t);
            fn proto_str_name(self) -> &'static str {
                self.as_str_name()
            }
        })*
    };
}

proto_enum!(
    CommandErrorType,
    CommandId,
    EventId,
    SampleRate,
    SessionTimeCodeRate,
    TaskStatus,
    TrackAttributeState,
    TrackFormat,
    TrackType,
    TransportState,
    RecordMode,
    TimelineLocationType,
    BasicTimeType,
);

/// Value of a proto enum read from JSON: either known to this build, or kept as the raw
/// text/number so newer hosts never make parsing fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnumValue<T> {
    Known(T),
    Unknown(String),
}

impl<T: ProtoEnum> EnumValue<T> {
    pub fn from_i32(n: i32) -> Self {
        T::try_from(n).map_or_else(|_| Self::Unknown(n.to_string()), Self::Known)
    }

    /// Accepts any alias (`TS_TransportRecording`, `TState_TransportRecording`) or a number.
    pub fn parse(s: &str) -> Self {
        if let Some(n) = value_of(T::PROTO_NAME, s) {
            return Self::from_i32(n);
        }
        match s.trim().parse::<i32>() {
            Ok(n) => Self::from_i32(n),
            Err(_) => Self::Unknown(s.to_string()),
        }
    }

    pub fn known(&self) -> Option<T> {
        match self {
            Self::Known(t) => Some(*t),
            Self::Unknown(_) => None,
        }
    }

    pub fn is(&self, value: T) -> bool {
        self.known() == Some(value)
    }

    /// Current (2025.06+) spelling when it exists, otherwise the first-declared one.
    pub fn display_name(&self) -> String {
        match self {
            Self::Known(t) => names_of(T::PROTO_NAME, (*t).into())
                .last()
                .copied()
                .unwrap_or(t.proto_str_name())
                .to_string(),
            Self::Unknown(raw) => format!("Unknown({raw})"),
        }
    }
}

impl<T: ProtoEnum> Default for EnumValue<T> {
    /// Proto3 JSON omits zero values, so a missing field means value 0.
    fn default() -> Self {
        Self::from_i32(0)
    }
}

impl<T: ProtoEnum> fmt::Display for EnumValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name())
    }
}

impl<'de, T: ProtoEnum> Deserialize<'de> for EnumValue<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<T: ProtoEnum> Visitor<'_> for V<T> {
            type Value = EnumValue<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "a {} name or number", T::PROTO_NAME)
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                Ok(EnumValue::parse(s))
            }
            fn visit_i64<E: de::Error>(self, n: i64) -> Result<Self::Value, E> {
                Ok(i32::try_from(n)
                    .map_or_else(|_| EnumValue::Unknown(n.to_string()), EnumValue::from_i32))
            }
            fn visit_u64<E: de::Error>(self, n: u64) -> Result<Self::Value, E> {
                Ok(i32::try_from(n)
                    .map_or_else(|_| EnumValue::Unknown(n.to_string()), EnumValue::from_i32))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(EnumValue::default())
            }
        }
        d.deserialize_any(V(PhantomData))
    }
}

impl<T: ProtoEnum> Serialize for EnumValue<T> {
    /// Serializes with the first-declared (oldest) name, understood by every host.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(t) => s.serialize_str(t.proto_str_name()),
            Self::Unknown(raw) => s.serialize_str(raw),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pb::{SampleRate, TaskStatus, TransportState};

    #[test]
    fn transport_state_accepts_old_and_new_names() {
        let old: EnumValue<TransportState> =
            serde_json::from_str("\"TS_TransportRecording\"").unwrap();
        let new: EnumValue<TransportState> =
            serde_json::from_str("\"TState_TransportRecording\"").unwrap();
        assert!(old.known().is_some());
        assert_eq!(old, new);
        let n: i32 = old.known().unwrap().into();
        assert_eq!(n, 3);
    }

    #[test]
    fn numbers_and_missing_values() {
        let v: EnumValue<TransportState> = serde_json::from_str("2").unwrap();
        assert_eq!(v, EnumValue::parse("TS_TransportStopped"));
        assert_eq!(
            EnumValue::<TransportState>::default(),
            EnumValue::parse("TState_Unknown")
        );
    }

    #[test]
    fn unknown_values_do_not_fail() {
        let v: EnumValue<TransportState> =
            serde_json::from_str("\"TState_TransportTeleporting\"").unwrap();
        assert_eq!(v, EnumValue::Unknown("TState_TransportTeleporting".into()));
        let v: EnumValue<TransportState> = serde_json::from_str("999").unwrap();
        assert_eq!(v, EnumValue::Unknown("999".into()));
    }

    #[test]
    fn task_status_and_sample_rate_aliases() {
        assert_eq!(
            EnumValue::<TaskStatus>::parse("Completed"),
            EnumValue::parse("TStatus_Completed")
        );
        assert_eq!(
            EnumValue::<SampleRate>::parse("SR_48000"),
            EnumValue::parse("SRate_48000")
        );
    }

    #[test]
    fn display_prefers_current_spelling() {
        assert_eq!(
            EnumValue::<TransportState>::parse("TS_TransportRecording").to_string(),
            "TState_TransportRecording"
        );
        assert_eq!(
            EnumValue::<TaskStatus>::parse("Completed").to_string(),
            "TStatus_Completed"
        );
    }

    #[test]
    fn serialize_uses_oldest_spelling() {
        let v = EnumValue::<TransportState>::parse("TState_TransportRecording");
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            "\"TS_TransportRecording\""
        );
    }

    #[test]
    fn host_spellings_outside_the_proto() {
        use crate::pb::TrackAttributeState;
        let v = EnumValue::<TrackAttributeState>::parse("None");
        assert!(v.known().is_some());
        assert_eq!(v, EnumValue::parse("TAState_None"));
        for (e, _, target) in HOST_ALIASES {
            assert!(
                value_of(e, target).is_some(),
                "{e}::{target} not in the proto"
            );
        }
    }

    #[test]
    fn alias_table_is_sorted() {
        assert!(
            ENUM_ALIASES
                .windows(2)
                .all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1))
        );
    }
}
