//! Lays the INOP band over the finished picture of a key or dial whose shortcut is blocked.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use sd_protocol::{ImageSource, Outbound};
use serde_json::Value;
use tiny_skia::Pixmap;

use super::stale;
use super::svg::Svg;
use super::{art, encode_png, Layer};
use crate::keys::instruments::ITEM;
use crate::outbound::{KeyUpdate, COMPOSITED};
use crate::remote::Blocked;

const PNG_URI: &str = "data:image/png;base64,";

/// The digest a key carries once the band is on it.
#[must_use]
pub fn digest(raw: &str, blocked: Blocked) -> String {
    let raw = raw.trim_start_matches(COMPOSITED);
    format!("{COMPOSITED}{raw}~inop{}", blocked.word())
}

/// Lays the band over a finished key or dial picture; an update without a readable picture is unchanged.
#[must_use]
pub fn stage(mut update: KeyUpdate, blocked: Blocked) -> KeyUpdate {
    let word = blocked.word();
    let mut staged = false;
    for command in &mut update.commands {
        match command {
            Outbound::SetImage { payload, .. } => {
                if let Some(image) = key_with_band(&payload.image, word) {
                    payload.image = image;
                    staged = true;
                }
            }
            Outbound::SetFeedback { payload, .. } => {
                let Some(picture) = payload.get_mut(ITEM) else {
                    continue;
                };
                if let Some(uri) = picture.as_str().and_then(|uri| dial_with_band(uri, word)) {
                    *picture = Value::String(uri);
                    staged = true;
                }
            }
            _ => {}
        }
    }
    if staged {
        update.digest = digest(&update.digest, blocked);
    }
    update
}

fn key_with_band(image: &ImageSource, word: &str) -> Option<ImageSource> {
    let mut svg = Svg::new();
    stale::band(&mut svg, word, stale::BAR_TEXT);
    let band = svg.finish();
    match image {
        ImageSource::Base64(uri) => band.png_image_over(&[Layer::opaque(&decode(uri)?)]),
        ImageSource::Path(path) => band.png_image_over(&[Layer::opaque(art::load(path)?.as_ref())]),
        ImageSource::Clear => return None,
    }
    .ok()
}

fn dial_with_band(uri: &str, word: &str) -> Option<String> {
    let mut dial = decode(uri)?;
    stale::dial_band(&mut dial, word).ok()?;
    encode(&dial)
}

fn decode(uri: &str) -> Option<Pixmap> {
    let png = STANDARD.decode(uri.strip_prefix(PNG_URI)?).ok()?;
    Pixmap::decode_png(&png).ok()
}

fn encode(pixmap: &Pixmap) -> Option<String> {
    let png = encode_png(pixmap).ok()?;
    Some(format!("{PNG_URI}{}", STANDARD.encode(png)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbound::DrainClass;
    use crate::render::stale::BAND_TOP;
    use crate::render::KEY_SIZE;
    use crate::style::Rgb;
    use serde_json::json;
    use tiny_skia::{Color, Paint, Rect, Transform};

    const BLUE: Rgb = Rgb(61, 157, 242);
    const MARKER: Rgb = Rgb(0, 255, 0);
    const FILL: &str = crate::render::stale::BAR_FILL;
    const EDGE: &str = crate::render::stale::BAR_EDGE;

    fn filled(width: u32, height: u32) -> Pixmap {
        let mut pixmap = Pixmap::new(width, height).expect("a surface");
        pixmap.fill(Color::from_rgba8(BLUE.0, BLUE.1, BLUE.2, 255));
        pixmap
    }

    fn update(command: Outbound) -> KeyUpdate {
        KeyUpdate::new(DrainClass::Gauge, "raw", vec![command])
    }

    fn key(image: ImageSource) -> KeyUpdate {
        update(Outbound::set_image("K", image))
    }

    fn dial(picture: &Pixmap) -> KeyUpdate {
        let uri = encode(picture).expect("encodes");
        update(Outbound::set_feedback("K", json!({ ITEM: uri })))
    }

    fn picture_of(update: &KeyUpdate) -> Pixmap {
        let uri = match &update.commands[..] {
            [Outbound::SetImage { payload, .. }] => match &payload.image {
                ImageSource::Base64(uri) => uri.as_str(),
                other => panic!("expected a drawn picture, got {other:?}"),
            },
            [Outbound::SetFeedback { payload, .. }] => payload[ITEM].as_str().expect("a data uri"),
            other => panic!("expected one picture, got {other:?}"),
        };
        decode(uri).expect("a PNG")
    }

    fn at(pixmap: &Pixmap, x: u32, y: u32) -> Rgb {
        let pixel = pixmap.pixel(x, y).expect("in bounds");
        Rgb(pixel.red(), pixel.green(), pixel.blue())
    }

    #[test]
    fn the_band_covers_the_bottom_of_a_full_size_picture() {
        let mut picture = filled(KEY_SIZE, KEY_SIZE);
        let mut paint = Paint::default();
        paint.set_color_rgba8(MARKER.0, MARKER.1, MARKER.2, 255);
        let edge = Rect::from_xywh(0.0, 0.0, 4.0, BAND_TOP).expect("a valid rect");
        picture.fill_rect(edge, &paint, Transform::identity(), None);

        let image = ImageSource::Base64(encode(&picture).expect("encodes"));
        let staged = stage(key(image), Blocked::Press);
        let drawn = picture_of(&staged);

        assert_eq!((drawn.width(), drawn.height()), (KEY_SIZE, KEY_SIZE));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // inside the key
        let top = BAND_TOP as u32;
        assert_eq!(at(&drawn, 1, top - 2), MARKER);
        assert_eq!(at(&drawn, 72, top - 2), BLUE);
        assert_eq!(at(&drawn, 72, top).to_string(), EDGE);
        assert_eq!(staged.digest, digest("raw", Blocked::Press));
    }

    #[test]
    fn the_band_has_the_stale_colours_and_the_picture_is_not_greyed() {
        let image = ImageSource::Base64(encode(&filled(KEY_SIZE, KEY_SIZE)).expect("encodes"));
        let drawn = picture_of(&stage(key(image), Blocked::Press));
        assert_eq!(at(&drawn, 72, 20), BLUE);
        assert_eq!(at(&drawn, 30, 130).to_string(), FILL);

        let drawn = picture_of(&stage(dial(&filled(200, 100)), Blocked::Both));
        assert_eq!((drawn.width(), drawn.height()), (200, 100));
        assert_eq!(at(&drawn, 100, 20), BLUE);
        assert_eq!(at(&drawn, 20, 90).to_string(), FILL);
    }

    #[test]
    fn a_bundled_lamp_gets_the_band_too() {
        let bundled = art::exclusive();
        let path = "imgs/ann/wpn_nominal_steady.png";
        bundled.plant(path);

        let staged = stage(key(ImageSource::Path(path.to_owned())), Blocked::Press);
        let drawn = picture_of(&staged);
        assert_eq!((drawn.width(), drawn.height()), (KEY_SIZE, KEY_SIZE));
        assert_eq!(at(&drawn, 30, 130).to_string(), FILL);
        assert_eq!(staged.digest, digest("raw", Blocked::Press));
    }

    #[test]
    fn a_dial_picture_gets_its_word() {
        let picture = filled(200, 100);
        let push = stage(dial(&picture), Blocked::Push);
        let turn = stage(dial(&picture), Blocked::Turn);
        assert_ne!(picture_of(&push), picture_of(&turn));
        assert_ne!(push.digest, turn.digest);
    }

    #[test]
    fn a_picture_that_cannot_be_read_is_left_alone() {
        let _bundled = art::exclusive();
        let not_png = STANDARD.encode("not a picture");
        for update in [
            key(ImageSource::png_base64(&not_png)),
            key(ImageSource::png_base64("%%%")),
            key(ImageSource::svg_base64(&not_png)),
            key(ImageSource::Path("imgs/ann/missing.png".to_owned())),
            key(ImageSource::Clear),
            update(Outbound::set_feedback("K", json!({ ITEM: "nonsense" }))),
            update(Outbound::set_feedback("K", json!({ ITEM: 7 }))),
            update(Outbound::set_feedback("K", json!({ "title": "x" }))),
            update(Outbound::set_feedback("K", json!(null))),
            update(Outbound::set_title("K", "x")),
        ] {
            // clone: stage consumes the update it is compared with
            assert_eq!(stage(update.clone(), Blocked::Press), update);
        }
    }
}
