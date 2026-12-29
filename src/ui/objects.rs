//! Small GObject wrappers used by Balun's virtualized sidebar models.
//!
//! These objects are constructed only on the GTK main thread from bounded,
//! URL-free controller projections. Stable domain identity is retained
//! separately from presentation text so a recycled list row or changed model
//! position can never become identity.

use std::cell::{Cell, RefCell};

use balun::controller::{ChannelSummary, DeviceSummary};
use balun::domain::{ChannelKey, DeviceId};
use balun::localization::device_sidebar::DeviceRowText;
use gtk::glib;
use gtk::subclass::prelude::*;

#[derive(Clone, Debug, Eq, PartialEq)]
struct DeviceRowProjection {
    device_id: DeviceId,
    title: String,
    subtitle: String,
}

impl DeviceRowProjection {
    fn from_summary(summary: &DeviceSummary) -> Self {
        let text = DeviceRowText::new(summary);
        Self {
            device_id: summary.device_id(),
            title: text.title,
            subtitle: text.subtitle,
        }
    }
}

mod device_imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct DeviceRowObject {
        pub device_id: Cell<Option<DeviceId>>,
        pub title: RefCell<String>,
        pub subtitle: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DeviceRowObject {
        const NAME: &'static str = "BalunDeviceRowObject";
        type Type = super::DeviceRowObject;
    }

    impl ObjectImpl for DeviceRowObject {}
}

glib::wrapper! {
    /// One URL-free row in the HDHomeRun device model.
    pub struct DeviceRowObject(ObjectSubclass<device_imp::DeviceRowObject>);
}

impl DeviceRowObject {
    pub(crate) fn from_summary(summary: &DeviceSummary) -> Self {
        let projection = DeviceRowProjection::from_summary(summary);
        let object: Self = glib::Object::builder().build();
        object.imp().device_id.set(Some(projection.device_id));
        object.imp().title.replace(projection.title);
        object.imp().subtitle.replace(projection.subtitle);
        object
    }

    /// Show `summary`'s text in place, keeping this object and so the list
    /// row GTK built for it. Identity never changes: a summary for another
    /// device leaves the row alone. Returns whether the text changed.
    pub(crate) fn refresh(&self, summary: &DeviceSummary) -> bool {
        let projection = DeviceRowProjection::from_summary(summary);
        if self.device_id() != Some(projection.device_id)
            || (*self.imp().title.borrow() == projection.title
                && *self.imp().subtitle.borrow() == projection.subtitle)
        {
            return false;
        }
        self.imp().title.replace(projection.title);
        self.imp().subtitle.replace(projection.subtitle);
        true
    }

    #[must_use]
    pub(crate) fn device_id(&self) -> Option<DeviceId> {
        self.imp().device_id.get()
    }

    #[must_use]
    pub(crate) fn title(&self) -> String {
        self.imp().title.borrow().clone()
    }

    #[must_use]
    pub(crate) fn subtitle(&self) -> String {
        self.imp().subtitle.borrow().clone()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ChannelRowProjection {
    key: ChannelKey,
    number: String,
    name: String,
    favorite: bool,
    drm: bool,
    hd: bool,
}

impl ChannelRowProjection {
    fn from_summary(summary: &ChannelSummary) -> Self {
        Self {
            key: summary.key().clone(),
            number: summary.key().guide_number().as_str().to_owned(),
            name: summary.name().to_owned(),
            favorite: summary.is_favorite(),
            drm: summary.is_drm(),
            hd: summary.is_hd(),
        }
    }
}

mod channel_imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct ChannelRowObject {
        pub key: RefCell<Option<ChannelKey>>,
        pub number: RefCell<String>,
        pub name: RefCell<String>,
        pub favorite: Cell<bool>,
        pub drm: Cell<bool>,
        pub hd: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChannelRowObject {
        const NAME: &'static str = "BalunChannelRowObject";
        type Type = super::ChannelRowObject;
    }

    impl ObjectImpl for ChannelRowObject {}
}

glib::wrapper! {
    /// One URL-free row in the selected device's channel model.
    pub struct ChannelRowObject(ObjectSubclass<channel_imp::ChannelRowObject>);
}

impl ChannelRowObject {
    pub(crate) fn from_summary(summary: &ChannelSummary) -> Self {
        let projection = ChannelRowProjection::from_summary(summary);
        let object: Self = glib::Object::builder().build();
        object.imp().key.replace(Some(projection.key));
        object.imp().number.replace(projection.number);
        object.imp().name.replace(projection.name);
        object.imp().favorite.set(projection.favorite);
        object.imp().drm.set(projection.drm);
        object.imp().hd.set(projection.hd);
        object
    }

    /// Whether this row already shows exactly `summary`, so a model that
    /// matches its lineup row for row can be left alone.
    #[must_use]
    pub(crate) fn matches(&self, summary: &ChannelSummary) -> bool {
        self.key()
            .map(|key| ChannelRowProjection {
                key,
                number: self.number(),
                name: self.name(),
                favorite: self.is_favorite(),
                drm: self.is_drm(),
                hd: self.is_hd(),
            })
            .is_some_and(|projection| projection == ChannelRowProjection::from_summary(summary))
    }

    /// Show `summary`'s name and flags in place, keeping this object and so
    /// the list row GTK built for it. Identity never changes: a summary for
    /// another ChannelKey leaves the row alone. Returns whether it changed.
    pub(crate) fn refresh(&self, summary: &ChannelSummary) -> bool {
        if self.key().as_ref() != Some(summary.key()) || self.matches(summary) {
            return false;
        }
        let projection = ChannelRowProjection::from_summary(summary);
        self.imp().number.replace(projection.number);
        self.imp().name.replace(projection.name);
        self.imp().favorite.set(projection.favorite);
        self.imp().drm.set(projection.drm);
        self.imp().hd.set(projection.hd);
        true
    }

    #[must_use]
    pub(crate) fn key(&self) -> Option<ChannelKey> {
        self.imp().key.borrow().clone()
    }

    #[must_use]
    pub(crate) fn number(&self) -> String {
        self.imp().number.borrow().clone()
    }

    #[must_use]
    pub(crate) fn name(&self) -> String {
        self.imp().name.borrow().clone()
    }

    #[must_use]
    pub(crate) fn is_favorite(&self) -> bool {
        self.imp().favorite.get()
    }

    #[must_use]
    pub(crate) fn is_drm(&self) -> bool {
        self.imp().drm.get()
    }

    #[must_use]
    pub(crate) fn is_hd(&self) -> bool {
        self.imp().hd.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use balun::controller::{ChannelSummary, DeviceSummary};
    use balun::domain::GuideNumber;

    fn device_id() -> DeviceId {
        DeviceId::new(0x105A_1232).unwrap()
    }

    #[test]
    fn channel_row_matches_only_an_identical_summary() {
        let key = ChannelKey::new(device_id(), GuideNumber::new("5.1").unwrap());
        let summary =
            ChannelSummary::new(key.clone(), "News".to_owned(), true, false, true).unwrap();
        let row = ChannelRowObject::from_summary(&summary);
        assert!(row.matches(&summary));
        let unfavorited = ChannelSummary::new(key, "News".to_owned(), false, false, true).unwrap();
        assert!(!row.matches(&unfavorited));
    }

    #[test]
    fn channel_row_refreshes_its_name_and_flags_in_place_but_never_its_key() {
        let key = ChannelKey::new(device_id(), GuideNumber::new("5.1").unwrap());
        let summary = |name: &str, favorite, drm| {
            ChannelSummary::new(key.clone(), name.to_owned(), favorite, drm, true).unwrap()
        };
        let row = ChannelRowObject::from_summary(&summary("News", false, false));
        assert!(!row.refresh(&summary("News", false, false)));
        assert!(row.refresh(&summary("Weather", true, true)));
        assert_eq!(row.name(), "Weather");
        assert!(row.is_favorite());
        assert!(row.is_drm());
        assert!(row.matches(&summary("Weather", true, true)));

        let other = ChannelKey::new(device_id(), GuideNumber::new("6.1").unwrap());
        let stranger =
            ChannelSummary::new(other, "Sports".to_owned(), false, false, false).unwrap();
        assert!(!row.refresh(&stranger));
        assert_eq!(row.key(), Some(key.clone()));
        assert_eq!(row.number(), "5.1");
        assert_eq!(row.name(), "Weather");
    }

    #[test]
    fn device_row_refreshes_its_text_in_place_but_never_its_identity() {
        let summary = |id, name: &str| {
            DeviceSummary::new(
                id,
                Some(name.to_owned()),
                None,
                Some(2),
                "192.0.2.10:65001".parse().unwrap(),
                vec!["192.0.2.10:65001".parse().unwrap()],
            )
            .unwrap()
        };
        let row = DeviceRowObject::from_summary(&summary(device_id(), "Living room"));
        assert!(!row.refresh(&summary(device_id(), "Living room")));
        assert!(row.refresh(&summary(device_id(), "Den")));
        assert_eq!(row.title(), "Den · 105A1232");

        let other = DeviceId::new(0x105A_1243).unwrap();
        assert!(!row.refresh(&summary(other, "Kitchen")));
        assert_eq!(row.device_id(), Some(device_id()));
        assert_eq!(row.title(), "Den · 105A1232");
    }

    #[test]
    fn device_projection_keeps_identity_separate_from_display_text() {
        let summary = DeviceSummary::new(
            device_id(),
            Some("Living room".to_owned()),
            Some("HDHR5-4K".to_owned()),
            Some(4),
            "192.0.2.10:65001".parse().unwrap(),
            vec![
                "192.0.2.10:65001".parse().unwrap(),
                "[2001:db8::10]:65001".parse().unwrap(),
            ],
        )
        .unwrap();

        let row = DeviceRowProjection::from_summary(&summary);

        assert_eq!(row.device_id, device_id());
        assert_eq!(row.title, "Living room · 105A1232");
        assert_eq!(
            row.subtitle,
            "HDHR5-4K · 4 tuners · 192.0.2.10:65001 · 2 addresses"
        );
    }

    #[test]
    fn channel_projection_retains_device_scoped_key_and_flags() {
        let key = ChannelKey::new(device_id(), GuideNumber::new("7.1").unwrap());
        let summary =
            ChannelSummary::new(key.clone(), "Synthetic News".to_owned(), true, false, true)
                .unwrap();

        let row = ChannelRowProjection::from_summary(&summary);

        assert_eq!(row.key, key);
        assert_eq!(row.number, "7.1");
        assert_eq!(row.name, "Synthetic News");
        assert!(row.favorite);
        assert!(!row.drm);
        assert!(row.hd);
    }

    #[test]
    fn gobject_rows_round_trip_their_stable_identity_and_display_fields() {
        let device = DeviceSummary::new(
            device_id(),
            Some("Living room".to_owned()),
            Some("HDHR5-4K".to_owned()),
            Some(4),
            "192.0.2.10:65001".parse().unwrap(),
            vec!["192.0.2.10:65001".parse().unwrap()],
        )
        .unwrap();
        let device_row = DeviceRowObject::from_summary(&device);
        assert_eq!(device_row.device_id(), Some(device_id()));
        assert_eq!(device_row.title(), "Living room · 105A1232");
        assert!(device_row.subtitle().contains("HDHR5-4K"));

        let key = ChannelKey::new(device_id(), GuideNumber::new("7.1").unwrap());
        let channel =
            ChannelSummary::new(key.clone(), "Synthetic News".to_owned(), true, true, true)
                .unwrap();
        let channel_row = ChannelRowObject::from_summary(&channel);
        assert_eq!(channel_row.key(), Some(key));
        assert_eq!(channel_row.number(), "7.1");
        assert_eq!(channel_row.name(), "Synthetic News");
        assert!(channel_row.is_favorite());
        assert!(channel_row.is_drm());
        assert!(channel_row.is_hd());
    }
}
