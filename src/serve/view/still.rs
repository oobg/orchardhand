//! One independent frame from the same broadcast as /video. No screenshot
//! command, capture number, shared picture cache or work on the input path.

use super::*;
use crate::control::picture;

pub(super) struct Still {
    pub(super) png: Vec<u8>,
    made: Option<Instant>,
    came: Instant,
}

impl Still {
    /// Decoding may take longer than a change of apps or a whole login.
    /// Check both the curtain and the latest report before sending any bytes.
    pub(super) fn allowed(&self, page: &Page) -> bool {
        let Some(screen) = &page.screen else {
            return false;
        };
        let heard = screen.fronts().and_then(|fronts| fronts.borrow().clone());
        let front = heard.as_ref().map(|heard| &heard.front);
        let fine = page.curtain.seen.borrow().fine;
        let visible = match page.desk.may_show(front) {
            // Even with no protected apps, never replay a frame from before
            // the current foreground (in particular, from before unlock).
            Ok(Shows::Everything) => heard.is_none_or(|heard| {
                self.made.unwrap_or(self.came).min(self.came) >= heard.since.into_std()
            }),
            Ok(Shows::ThisApp) => heard.is_some_and(|heard| {
                Fine::so_far(&heard, None, page.desk.late_news()).allows(self.made, self.came)
                    == Some(true)
            }),
            Err(_) => false,
        };
        visible
            && fine.allows(self.made, self.came) == Some(true)
            && page.desk.logins().may_show(self.made, self.came)
            && !screen.is_paused()
    }
}

impl Page {
    pub(super) async fn still(&self, began: Instant) -> Option<Still> {
        let screen = self.screen.as_ref()?;
        let _watching = self.curtain.watch();
        let mut seen = self.curtain.seen.subscribe();
        // Subscribing starts the stream and its foreground reports. Waiting
        // for permission before subscribing could wait forever.
        let mut viewer = screen.watch();
        let mut asked = Instant::now();
        // The first report can follow the first key frame. Skip that frame
        // and keep looking, even with no protected apps (it could be locked).
        let began = if let Some(mut fronts) = screen.fronts() {
            let first = fronts.wait_for(Option::is_some).await.ok()?;
            began.max(first.as_ref()?.since.into_std())
        } else {
            began
        };
        let logins = self.desk.logins();
        loop {
            seen.wait_for(|s| s.fine.allows_new()).await.ok()?;
            if asked.elapsed() >= ASK_KEY {
                screen.wants_key();
                asked = Instant::now();
            }
            let frame = match timeout(
                ASK_KEY.saturating_sub(asked.elapsed()),
                viewer.frames.recv(),
            )
            .await
            {
                Ok(Ok(frame)) if frame.is_key => frame,
                Ok(Err(broadcast::error::RecvError::Closed)) => return None,
                _ => continue,
            };
            let made = frame.made.map(tokio::time::Instant::into_std);
            let came = frame.came.into_std();
            self.is_undated
                .store(made.is_none() && logins.needs_times(), Ordering::SeqCst);
            if made.unwrap_or(came).min(came) < began
                || seen.borrow().fine.allows(made, came) == Some(false)
            {
                continue;
            }
            if !logins.may_show(made, came) {
                return None;
            }
            let decision = |s: &Seen| s.fine.allows(made, came);
            let allowed = {
                let known = seen.wait_for(|s| decision(s).is_some()).await.ok()?;
                decision(&known) == Some(true)
            };
            if !allowed || !logins.may_show(made, came) || screen.is_paused() {
                return None;
            }
            let permit = self.decoders.clone().try_acquire_owned().ok()?;
            let size = screen.size();
            let png = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                decode(&frame.data, size)
            })
            .await
            .ok()??;
            return Some(Still { png, made, came });
        }
    }
}

fn decode(data: &[u8], size: Option<(u32, u32)>) -> Option<Vec<u8>> {
    let mut decoder = rusty_h265::Decoder::new();
    decoder.max_luma_samples = 4096 * 2160;
    decoder.push_annexb(data, None).ok()?;
    decoder.flush();
    if decoder.stats.errors != 0 || decoder.stats.generated_refs != 0 || decoder.stats.pictures != 1
    {
        return None;
    }
    let frame = decoder.next_frame().ok()?;
    let pixels = pixels(&frame.picture, size)?;
    picture::encode(&pixels, png::Compression::Fastest)
}

fn pixels(frame: &rusty_h265::Picture, size: Option<(u32, u32)>) -> Option<picture::Picture> {
    let (x, y, mut width, mut height) = frame.crop;
    if width == 0
        || height == 0
        || x.checked_add(width)? > frame.width()
        || y.checked_add(height)? > frame.height()
        || !(8..=12).contains(&frame.bit_depth_luma)
        || !(8..=12).contains(&frame.bit_depth_chroma)
    {
        return None;
    }
    // As in page.js shown(): trim only a small amount of right/bottom
    // padding, never a different orientation or a differently sized stream.
    if let Some((w, h)) = size {
        let (w, h) = (w as usize, h as usize);
        let fits =
            |screen, frame: usize| screen > 0 && frame.checked_sub(screen).is_some_and(|n| n < 64);
        if fits(w, width) && fits(h, height) {
            (width, height) = (w, h);
        }
    }
    let (dx, dy) = match frame.chroma_format_idc {
        1 => (2, 2),
        2 => (2, 1),
        3 => (1, 1),
        _ => return None,
    };
    let [luma, cb, cr] = &frame.planes;
    if (x + width).div_ceil(dx) > cb.width.min(cr.width)
        || (y + height).div_ceil(dy) > cb.height.min(cr.height)
    {
        return None;
    }
    let line = width * 3;
    let mut data = Vec::with_capacity(height * line);
    let chroma = |v: u16| i32::from(v >> (frame.bit_depth_chroma - 8)) - 128;
    let channel = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
    for row in y..y + height {
        let (ys, us, vs) = (luma.row(row), cb.row(row / dy), cr.row(row / dy));
        for col in x..x + width {
            // Limited-range BT.709 Y'CbCr to RGB, with eight fractional bits.
            let light = 298 * (i32::from(ys[col] >> (frame.bit_depth_luma - 8)) - 16);
            let (u, v) = (chroma(us[col / dx]), chroma(vs[col / dx]));
            data.extend_from_slice(&[
                channel(light + 459 * v),
                channel(light - 55 * u - 136 * v),
                channel(light + 541 * u),
            ]);
        }
    }
    Some(picture::Picture {
        width,
        height,
        pixel: 3,
        line,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_key_frame_makes_a_still() {
        let light = include_bytes!("pretend-light.h265");
        let dark = include_bytes!("pretend-dark.h265");
        let a = decode(light, None).unwrap();
        let b = decode(dark, None).unwrap();
        assert_ne!(a, b);
        let a = picture::decode(&a).unwrap();
        assert!(a.height > a.width && a.width > 100);
        let size = ((a.width - 2) as u32, (a.height - 4) as u32);
        let trimmed = picture::decode(&decode(light, Some(size)).unwrap()).unwrap();
        assert_eq!((trimmed.width, trimmed.height), (a.width - 2, a.height - 4));
        assert!(decode(&light[..6], None).is_none());
        assert!(decode(&[light.as_slice(), dark.as_slice()].concat(), None).is_none());
    }

    #[test]
    fn the_screen_is_cropped_inside_the_conformance_window_before_turning() {
        let mut source = rusty_h265::Picture::new(120, 200, 1, 8, 8);
        source.crop = (2, 4, 112, 192);
        source.planes[0].data.fill(16);
        source.planes[1].data.fill(128);
        source.planes[2].data.fill(128);
        source.planes[0].row_mut(4)[2] = 235;
        let cropped = pixels(&source, Some((110, 190))).unwrap();
        assert_eq!((cropped.width, cropped.height), (110, 190));
        assert_eq!(&cropped.data[..6], &[255, 255, 255, 0, 0, 0]);
        for size in [(190, 110), (48, 192), (112, 193)] {
            let all = pixels(&source, Some(size)).unwrap();
            assert_eq!((all.width, all.height), (112, 192));
        }
        source.crop = (2, 4, 120, 200);
        assert!(pixels(&source, None).is_none());
    }
}
