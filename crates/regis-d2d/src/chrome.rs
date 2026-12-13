use crate::{Point, Rect, Size};

pub const CAPTION_HEIGHT: f32 = 40.0;
pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

impl CaptionButton {
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    pub fn rect(self, size: Size) -> Rect {
        let index = match self {
            Self::Minimize => 3.0,
            Self::Maximize => 2.0,
            Self::Close => 1.0,
        };
        Rect::new(
            size.width - index * CAPTION_BUTTON_WIDTH,
            0.0,
            CAPTION_BUTTON_WIDTH,
            CAPTION_HEIGHT,
        )
    }

    pub fn at(point: Point, size: Size) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|button| button.rect(size).contains(point))
    }
}

pub fn physical_to_dip(point: Point, size: Size, dpi: f32) -> (Point, Size) {
    let scale = dpi / 96.0;
    (
        Point::new(point.x / scale, point.y / scale),
        Size::new(size.width / scale, size.height / scale),
    )
}
