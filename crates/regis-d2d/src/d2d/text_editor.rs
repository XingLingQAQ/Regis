use super::*;
use std::ops::Range;

pub struct TextEditorAppearance<'a> {
    pub scroll: Option<&'a std::cell::Cell<Point>>,
    pub palette: theme::ThemePalette,
    pub caret_visible: bool,
    pub selection_ink: Color,
}

pub struct TextEditorLayout {
    layout: IDWriteTextLayout,
    text: String,
    origin: Point,
    caret: Rect,
}

impl TextEditorLayout {
    pub fn hit_test(&self, point: Point) -> Result<usize> {
        let mut trailing = BOOL(0);
        let mut inside = BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            self.layout.HitTestPoint(
                point.x - self.origin.x,
                point.y - self.origin.y,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )?;
        }
        let units = metrics.textPosition
            + if trailing.as_bool() {
                metrics.length
            } else {
                0
            };
        let mut utf16 = 0;
        for (index, ch) in self.text.char_indices() {
            if utf16 >= units {
                return Ok(index);
            }
            utf16 += ch.len_utf16() as u32;
        }
        Ok(self.text.len())
    }
    pub fn position(&self, byte: usize) -> Result<Point> {
        let byte = self.text.floor_char_boundary(byte.min(self.text.len()));
        let mut x = 0.0;
        let mut y = 0.0;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            self.layout.HitTestTextPosition(
                self.text[..byte].encode_utf16().count() as u32,
                false,
                &mut x,
                &mut y,
                &mut metrics,
            )?;
        }
        Ok(Point::new(
            self.origin.x + x,
            self.origin.y + y + metrics.height / 2.0,
        ))
    }
}

impl D2dResources {
    pub fn editor_layout(
        &self,
        text: &str,
        rect: Rect,
        style: TextStyle,
        caret: usize,
        multiline: bool,
    ) -> Result<TextEditorLayout> {
        self.scrolled_editor_layout(text, rect, style, caret, multiline, Point::default())
    }
    pub fn scrolled_editor_layout(
        &self,
        text: &str,
        rect: Rect,
        style: TextStyle,
        caret: usize,
        multiline: bool,
        scroll: Point,
    ) -> Result<TextEditorLayout> {
        let caret = text.floor_char_boundary(caret.min(text.len()));
        let layout = self.text_layout(
            text,
            if multiline { style.wrapped() } else { style },
            rect.size(),
            TextAlign::Left,
        )?;
        let mut x = 0.0;
        let mut y = 0.0;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            layout.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_NONE,
                    ..Default::default()
                },
                None,
            )?;
            layout.HitTestTextPosition(
                text[..caret].encode_utf16().count() as u32,
                false,
                &mut x,
                &mut y,
                &mut metrics,
            )?;
        }
        let offset = if multiline {
            Point::new(
                0.0,
                scroll
                    .y
                    .min(y)
                    .max(y + metrics.height - rect.height)
                    .max(0.0),
            )
        } else {
            Point::new(scroll.x.min(x).max(x + 1.0 - rect.width).max(0.0), 0.0)
        };
        let origin = Point::new(rect.x - offset.x, rect.y - offset.y);
        Ok(TextEditorLayout {
            layout,
            text: text.into(),
            origin,
            caret: Rect::new(origin.x + x, origin.y + y, 1.0, metrics.height),
        })
    }
}

impl DrawCtx<'_> {
    pub fn resources(&self) -> D2dResources {
        self.resources.clone()
    }

    pub fn draw_text_editor(
        &mut self,
        text: &str,
        rect: Rect,
        style: TextStyle,
        selection: Option<(Range<usize>, usize)>,
        multiline: bool,
    ) -> Result<()> {
        self.draw_themed_text_editor(
            text,
            rect,
            style,
            selection,
            multiline,
            TextEditorAppearance {
                palette: theme::ThemePalette::LIGHT,
                caret_visible: true,
                selection_ink: theme::ThemePalette::LIGHT.tx,
                scroll: None,
            },
        )
    }
    pub fn draw_themed_text_editor(
        &mut self,
        text: &str,
        rect: Rect,
        style: TextStyle,
        selection: Option<(Range<usize>, usize)>,
        multiline: bool,
        appearance: TextEditorAppearance<'_>,
    ) -> Result<()> {
        let offset = appearance
            .scroll
            .map_or(Point::default(), std::cell::Cell::get);
        let editor = self.resources.scrolled_editor_layout(
            text,
            rect,
            style,
            selection.as_ref().map_or(0, |s| s.1),
            multiline,
            offset,
        )?;
        if let Some(scroll) = appearance.scroll {
            scroll.set(Point::new(
                rect.x - editor.origin.x,
                rect.y - editor.origin.y,
            ));
        }
        let mut selected_rects = Vec::new();
        if let Some((range, _)) = &selection
            && !range.is_empty()
        {
            let utf16_start = text[..range.start].encode_utf16().count() as u32;
            let utf16_len = text[range.clone()].encode_utf16().count() as u32;
            let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); utf16_len as usize + 1];
            let mut count = 0;
            unsafe {
                editor.layout.HitTestTextRange(
                    utf16_start,
                    utf16_len,
                    editor.origin.x,
                    editor.origin.y,
                    Some(&mut metrics),
                    &mut count,
                )?;
            }
            selected_rects.extend(
                metrics[..count as usize]
                    .iter()
                    .map(|m| Rect::new(m.left, m.top, m.width, m.height)),
            );
        }
        self.push_clip(rect);
        for &selected in &selected_rects {
            self.fill_rect(selected, appearance.palette.mark);
        }
        self.set_color(appearance.palette.tx);
        unsafe {
            self.target.DrawTextLayout(
                vector(editor.origin),
                &editor.layout,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        if appearance.selection_ink != appearance.palette.tx {
            self.set_color(appearance.selection_ink);
            for selected in selected_rects {
                self.push_clip(selected);
                unsafe {
                    self.target.DrawTextLayout(
                        vector(editor.origin),
                        &editor.layout,
                        self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                self.pop_clip()?;
            }
        }
        if selection.is_some() && appearance.caret_visible {
            self.fill_rect(editor.caret, appearance.palette.tx);
        }
        self.pop_clip()
    }
}
