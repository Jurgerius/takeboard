//! PTSL event system (Pro Tools 2025.06+): `SubscribeToEvents` + streaming `PollEvents`.

use std::pin::Pin;
use std::task::{Context, Poll};

use serde::Deserialize;
use tokio_stream::Stream;

use crate::enums::{EnumValue, ProtoEnum};
use crate::pb;

/// Events TakeBoard subscribes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    SessionOpened,
    SessionClosed,
    TrackRecordEnabledStateChanged,
    TrackNameChanged,
    TrackDeleted,
}

impl EventKind {
    pub(crate) fn id(self) -> pb::EventId {
        match self {
            Self::SessionOpened => pb::EventId::EIdSessionOpened,
            Self::SessionClosed => pb::EventId::EIdSessionClosed,
            Self::TrackRecordEnabledStateChanged => pb::EventId::EIdTrackRecordEnabledStateChanged,
            Self::TrackNameChanged => pb::EventId::EIdTrackNameChanged,
            Self::TrackDeleted => pb::EventId::EIdTrackDeleted,
        }
    }

    pub fn proto_name(self) -> &'static str {
        self.id().proto_str_name()
    }

    /// Track events are subscribed per track (`{"track_id": ...}`).
    pub fn is_per_track(self) -> bool {
        !matches!(self, Self::SessionOpened | Self::SessionClosed)
    }
}

/// One event delivered by `PollEvents`.
#[derive(Clone, Debug)]
pub struct Event {
    pub id: EnumValue<pb::EventId>,
    /// Parsed `event_data_json` (`Null` when empty, a string when it is not JSON).
    pub data: serde_json::Value,
}

impl Event {
    pub fn kind(&self) -> Option<EventKind> {
        use EventKind as K;
        [
            K::SessionOpened,
            K::SessionClosed,
            K::TrackRecordEnabledStateChanged,
            K::TrackNameChanged,
            K::TrackDeleted,
        ]
        .into_iter()
        .find(|k| self.id.is(k.id()))
    }

    /// Parses a `PollEvents` response body. `None` when the body carries no event.
    pub(crate) fn from_poll_body(body: &str) -> Option<Self> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Data {
            event_id: EnumValue<pb::EventId>,
            event_data_json: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Body {
            event: Option<Data>,
        }
        if body.trim().is_empty() {
            return None;
        }
        let ev = serde_json::from_str::<Body>(body).ok()?.event?;
        let raw = ev.event_data_json.trim();
        let data = if raw.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_string()))
        };
        Some(Self {
            id: ev.event_id,
            data,
        })
    }
}

/// Stream of events from `PollEvents`. Ends when Pro Tools closes the stream; an `Err` item
/// means the connection is lost and the state is unknown.
pub struct EventStream {
    pub(crate) inner: Pin<Box<dyn Stream<Item = crate::Result<Event>> + Send>>,
}

impl Stream for EventStream {
    type Item = crate::Result<Event>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_poll_body() {
        let body = r#"{"event":{"event_id":"EId_TrackRecordEnabledStateChanged",
            "event_data_json":"\n{\n  \"track_id\":\"{00000000-2a}\",\n  \"state\":true\n}\n"}}"#;
        let e = Event::from_poll_body(body).unwrap();
        assert_eq!(e.kind(), Some(EventKind::TrackRecordEnabledStateChanged));
        assert_eq!(e.data["state"], serde_json::Value::Bool(true));
    }

    #[test]
    fn empty_and_unknown_events() {
        assert!(Event::from_poll_body("").is_none());
        assert!(Event::from_poll_body("{}").is_none());
        let e = Event::from_poll_body(r#"{"event":{"event_id":"EId_SomethingNew"}}"#).unwrap();
        assert_eq!(e.kind(), None);
        assert!(e.data.is_null());
    }
}
