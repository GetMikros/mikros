//! Tests of mikros-window-preview-v1.xml and mikros-snap-offer-v1.xml: the
//! message table of each generated interface (names, destructor flags and
//! argument types) is compared with fixed lists, and the interface of each
//! object argument is read from the files.

#[cfg(test)]
mod tests {
    use crate::wayland::protocols::{
        mikros_snap_offer_v1, mikros_window_preview_manager_v1, mikros_window_preview_v1,
    };
    use crate::wayland::wire::{ArgType as T, Interface, Message};

    /// The name, whether it destroys the object, and the types of the
    /// arguments of each message, in order.
    fn shape(messages: &[Message]) -> Vec<(&'static str, bool, Vec<T>)> {
        messages
            .iter()
            .map(|m| (m.name, m.destructor, m.args.to_vec()))
            .collect()
    }

    fn string() -> T {
        T::String { nullable: false }
    }

    fn object() -> T {
        T::Object { nullable: false }
    }

    fn new_id(interface: &'static str) -> T {
        T::NewId {
            interface: Some(interface),
        }
    }

    fn versions(interface: &Interface) -> (&'static str, u32) {
        (interface.name, interface.version)
    }

    #[test]
    fn the_preview_manager_creates_previews_and_is_destroyed() {
        let interface = &mikros_window_preview_manager_v1::INTERFACE;
        assert_eq!(versions(interface), ("mikros_window_preview_manager_v1", 1));

        assert_eq!(
            shape(interface.requests),
            [
                (
                    "create_preview",
                    false,
                    vec![new_id("mikros_window_preview_v1"), object(), object()]
                ),
                ("destroy", true, vec![]),
            ]
        );
        assert!(interface.events.is_empty());
    }

    #[test]
    fn a_preview_has_a_rectangle_a_radius_and_says_when_its_window_is_gone() {
        let interface = &mikros_window_preview_v1::INTERFACE;
        assert_eq!(versions(interface), ("mikros_window_preview_v1", 1));

        assert_eq!(
            shape(interface.requests),
            [
                (
                    "set_rectangle",
                    false,
                    vec![T::Int, T::Int, T::Uint, T::Uint]
                ),
                ("set_radius", false, vec![T::Uint]),
                ("destroy", true, vec![]),
            ]
        );
        assert_eq!(shape(interface.events), [("gone", false, vec![])]);
    }

    #[test]
    fn the_snap_offer_takes_a_pick_or_a_dismissal() {
        let interface = &mikros_snap_offer_v1::INTERFACE;
        assert_eq!(versions(interface), ("mikros_snap_offer_v1", 1));

        assert_eq!(
            shape(interface.requests),
            [
                ("pick", false, vec![T::Uint, T::Uint, T::Uint]),
                ("dismiss", false, vec![T::Uint]),
                ("destroy", true, vec![]),
            ]
        );
    }

    #[test]
    fn the_snap_offer_sends_slots_candidates_and_the_pairs_that_fit() {
        let interface = &mikros_snap_offer_v1::INTERFACE;

        assert_eq!(
            shape(interface.events),
            [
                ("begin", false, vec![T::Uint, object()]),
                (
                    "slot",
                    false,
                    vec![T::Uint, T::Uint, T::Int, T::Int, T::Uint, T::Uint]
                ),
                (
                    "candidate",
                    false,
                    vec![T::Uint, T::Uint, string(), string()]
                ),
                ("fit", false, vec![T::Uint, T::Uint, T::Uint]),
                ("done", false, vec![T::Uint]),
                ("end", false, vec![T::Uint]),
            ]
        );
    }

    #[test]
    fn the_object_arguments_name_their_interfaces() {
        let previews = include_str!("../../protocols/mikros-window-preview-v1.xml");
        let offer = include_str!("../../protocols/mikros-snap-offer-v1.xml");

        for line in [
            r#"<arg name="id" type="new_id" interface="mikros_window_preview_v1"/>"#,
            r#"<arg name="surface" type="object" interface="wl_surface"/>"#,
            r#"<arg name="window" type="object" interface="mikros_toplevel_handle_v1"/>"#,
        ] {
            assert!(previews.contains(line), "{line}");
        }
        assert!(offer.contains(r#"<arg name="output" type="object" interface="wl_output"/>"#));
    }
}
