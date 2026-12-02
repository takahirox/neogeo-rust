//! Scanline rendering from LSPC registers, VRAM, palette RAM and raw chips.

pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 224;
pub(crate) const ACTIVE_START: u16 = 24;
pub(crate) const VBLANK: u16 = ACTIVE_START + HEIGHT as u16;
pub(crate) const LINES: u16 = 264;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Video {
    vram: Vec<u16>,
    palette: [Vec<u16>; 2],
    colors: [Vec<u32>; 2],
    address: u16,
    modulo: u16,
    mode: u16,
    timer_reload: u32,
    timer: Option<u64>,
    animation: u8,
    animation_delay: u8,
    pub irq: u8,
    pub bank: usize,
    pub shadow: bool,
    pub pixels: Vec<u32>,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            vram: vec![0; 0x8800],
            palette: std::array::from_fn(|_| vec![0; 4096]),
            colors: std::array::from_fn(|_| vec![0xff000000; 4096]),
            address: 0,
            modulo: 0,
            mode: 0,
            timer_reload: 0,
            timer: None,
            animation: 0,
            animation_delay: 0,
            irq: 1,
            bank: 0,
            shadow: false,
            pixels: vec![0xff000000; WIDTH * HEIGHT],
        }
    }
}

impl Video {
    pub fn register(&self, address: u32, line: u16) -> u16 {
        match address & 6 {
            0 | 2 => self.vram[self.address as usize],
            4 => self.modulo,
            _ => ((0xf8 + line) << 7) | u16::from(self.animation),
        }
    }

    pub fn write_register(&mut self, address: u32, value: u16) {
        match address & 14 {
            0 => {
                self.address = if value & 0x8000 != 0 {
                    value & 0x87ff
                } else {
                    value
                }
            }
            2 => {
                self.vram[self.address as usize] = value;
                let upper = self.address & 0x8000;
                let mask = if upper == 0 { 0x7fff } else { 0x07ff };
                self.address = upper | (self.address.wrapping_add(self.modulo) & mask);
            }
            4 => self.modulo = value,
            6 => self.mode = value,
            8 => self.timer_reload = (self.timer_reload & 0xffff) | (u32::from(value) << 16),
            10 => {
                self.timer_reload = (self.timer_reload & 0xffff0000) | u32::from(value);
                if self.mode & 0x20 != 0 {
                    self.reload_timer();
                }
            }
            12 => self.irq &= !(value as u8 & 7),
            _ => {}
        }
    }

    fn reload_timer(&mut self) {
        // Four master clocks per pixel.
        self.timer = Some((u64::from(self.timer_reload) + 1) * 4);
    }

    pub fn tick(&mut self, clocks: u32) {
        let Some(remaining) = self.timer else { return };
        let clocks = u64::from(clocks);
        if remaining > clocks {
            self.timer = Some(remaining - clocks);
            return;
        }
        if self.mode & 0x10 != 0 {
            self.irq |= 2;
        }
        if self.mode & 0x80 != 0 {
            self.reload_timer();
            let period = self.timer.unwrap();
            self.timer = Some(period - (clocks - remaining) % period);
        } else {
            self.timer = None;
        }
    }

    pub fn vblank(&mut self) {
        self.irq |= 4;
        if self.mode & 0x40 != 0 {
            self.reload_timer();
        }
        if self.animation_delay == 0 {
            self.animation_delay = (self.mode >> 8) as u8;
            self.animation = (self.animation + 1) & 7;
        } else {
            self.animation_delay -= 1;
        }
    }

    pub fn palette_word(&self, address: u32) -> u16 {
        self.palette[self.bank][(address as usize >> 1) & 4095]
    }

    pub fn palette_write(&mut self, address: u32, value: u16) {
        let index = (address as usize >> 1) & 4095;
        self.palette[self.bank][index] = value;
        self.colors[self.bank][index] = color(value);
    }

    pub fn render(&mut self, scanline: u16, sprites: &[u8], fix: &[u8], zoom: &[u8]) {
        let row = usize::from(scanline - ACTIVE_START);
        let out = &mut self.pixels[row * WIDTH..][..WIDTH];
        let colors = &self.colors[self.bank];
        out.fill(colors[4095]);

        let mut x = 0;
        let mut y = 0;
        let mut height = 0;
        let mut vertical = 0;
        let mut previous_width = 0;
        let mut visible = 0;
        for sprite in 0..381 {
            let scb2 = self.vram[0x8000 + sprite];
            let scb3 = usize::from(self.vram[0x8200 + sprite]);
            let width = usize::from((scb2 >> 8) & 15) + 1;
            if scb3 & 64 != 0 {
                x = (x + previous_width) & 511;
            } else {
                x = usize::from(self.vram[0x8400 + sprite] >> 7);
                y = (496 - (scb3 >> 7) as i32) & 511;
                height = (scb3 & 63).min(32) * 16;
                vertical = usize::from(scb2 & 255);
            }
            previous_width = width;
            let line = ((row as i32 - y) & 511) as usize;
            if line >= height {
                continue;
            }
            if visible == 96 {
                break;
            }
            visible += 1;
            let source = if line < 256 {
                usize::from(zoom[vertical * 256 + line])
            } else {
                usize::from(zoom[vertical * 256 + (511 - line)]) ^ 511
            };
            let index = sprite * 64 + (source >> 4) * 2;
            let attributes = usize::from(self.vram[index + 1]);
            let mut tile = usize::from(self.vram[index]) | ((attributes & 0xf0) << 12);
            if self.mode & 8 == 0 {
                let animated = if attributes & 8 != 0 {
                    7
                } else if attributes & 4 != 0 {
                    3
                } else {
                    0
                };
                tile = (tile & !animated) | (usize::from(self.animation) & animated);
            }
            let Some(data) = sprites.get(tile * 128..tile * 128 + 128) else {
                continue;
            };
            let tile_y = (source & 15) ^ if attributes & 2 != 0 { 15 } else { 0 };
            let palette = (attributes >> 8) * 16;
            let mut output_x = x;
            // Horizontal decimation selects pixels in the LSPC's fixed
            // center-first order. The stored tile data remains unscaled.
            const RANK: [usize; 16] = [8, 14, 4, 10, 2, 16, 6, 12, 1, 9, 7, 13, 3, 15, 5, 11];
            for (source_x, rank) in RANK.into_iter().enumerate() {
                if rank > width {
                    continue;
                }
                let tile_x = source_x ^ if attributes & 1 != 0 { 15 } else { 0 };
                let pixel = sprite_pixel(data, tile_x, tile_y);
                if output_x < WIDTH && pixel != 0 {
                    out[output_x] = colors[palette + pixel];
                }
                output_x = (output_x + 1) & 511;
            }
        }

        let fix_y = row + 16;
        for (column, block) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let entry = usize::from(self.vram[0x7000 + column * 32 + fix_y / 8]);
            let tile = (entry & 4095) * 32;
            let Some(data) = fix.get(tile..tile + 32) else {
                continue;
            };
            let palette = (entry >> 12) * 16;
            for (x, target) in block.iter_mut().enumerate() {
                let pair = data[((x / 2) ^ 2) * 8 + fix_y % 8];
                let pixel = usize::from((pair >> ((x & 1) * 4)) & 15);
                if pixel != 0 {
                    *target = colors[palette + pixel];
                }
            }
        }
        if self.shadow {
            for target in out {
                *target = 0xff000000 | ((*target >> 1) & 0x7f7f7f);
            }
        }
    }
}

fn sprite_pixel(tile: &[u8], x: usize, y: usize) -> usize {
    let base = (if x < 8 { 64 } else { 0 }) + y * 4;
    let bit = x & 7;
    [0, 2, 1, 3]
        .into_iter()
        .enumerate()
        .fold(0, |pixel, (plane, offset)| {
            pixel | (usize::from((tile[base + offset] >> bit) & 1) << plane)
        })
}

fn color(value: u16) -> u32 {
    let channel = |shift, lsb| {
        let bits = u32::from(((value >> shift) & 15u16) << 1 | ((value >> lsb) & 1u16));
        let level = (bits << 3) | (bits >> 2);
        if value & 0x8000 != 0 {
            (level * 3) / 4
        } else {
            level
        }
    };
    0xff000000 | channel(8, 14) | channel(4, 13) << 8 | channel(0, 12) << 16
}

impl Video {
    pub fn valid_state(&self) -> bool {
        self.vram.len() == 0x8800
            && usize::from(self.address) < self.vram.len()
            && self.palette.iter().all(|bank| bank.len() == 4096)
            && self.colors.iter().all(|bank| bank.len() == 4096)
            && self.pixels.len() == WIDTH * HEIGHT
            && self.bank < 2
            && self.irq <= 7
            && self.animation <= 7
            && self
                .timer
                .is_none_or(|timer| (1..=0x400000000).contains(&timer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vram_modulo_wraps_inside_the_active_bank() {
        let mut video = Video::default();
        video.write_register(4, 1);
        video.write_register(0, 0x87ff);
        video.write_register(2, 0x789a);
        assert_eq!(video.address, 0x8000);
        video.write_register(0, 0xffff);
        assert_eq!(video.register(2, 0), 0x789a);
        assert_eq!(video.register(0, 0), 0x789a);
        video.write_register(0, 0x7fff);
        video.write_register(2, 1);
        assert_eq!(video.address, 0);
    }

    #[test]
    fn raster_timer_counts_pixels_and_acknowledges_separate_sources() {
        let mut video = Video::default();
        video.write_register(6, 0xb0);
        video.write_register(10, 2);
        video.tick(11);
        assert_eq!(video.irq, 1);
        video.tick(1);
        assert_eq!(video.irq, 3);
        video.vblank();
        video.write_register(12, 2);
        assert_eq!(video.irq, 5);
        video.tick(12);
        assert_eq!(video.irq, 7);
    }

    #[test]
    fn fix_overlays_chained_and_flipped_sprite_pixels() {
        let mut video = Video::default();
        // Color 1 in palette 1 is red. Color 2 of the same palette is green.
        video.palette_write(2 * 17, 0x4f00);
        video.palette_write(2 * 18, 0x20f0);
        let mut sprite = [0; 128];
        sprite[64] = 1;
        let mut fix = [0; 64];
        fix[32 + 16] = 2;
        let mut zoom = [0; 65536];
        for (i, value) in zoom[65280..].iter_mut().enumerate() {
            *value = i as u8;
        }
        video.vram[0x8000] = 0xfff;
        video.vram[0x8200] = (496 << 7) | 1;
        video.vram[1] = 0x100;
        video.vram[0x8001] = 0xfff;
        video.vram[0x8201] = 0x40;
        video.vram[65] = 0x101;
        video.vram[0x7002] = 0x1001;
        video.render(ACTIVE_START, &sprite, &fix, &zoom);
        assert_eq!(video.pixels[0], 0xff00ff00);
        assert_eq!(video.pixels[1], 0xff000000);
        assert_eq!(video.pixels[16], 0xff000000);
        assert_eq!(video.pixels[31], 0xff0000ff);
    }

    #[test]
    fn horizontal_shrink_keeps_even_columns_at_half_width() {
        let mut video = Video::default();
        video.palette_write(2, 0x4f00);
        video.palette_write(4, 0x20f0);
        // Even source columns are red and odd columns are green.
        let mut sprite = [0; 128];
        for half in [0, 64] {
            sprite[half] = 0x55;
            sprite[half + 2] = 0xaa;
        }
        video.vram[0x8000] = 0x07ff;
        video.vram[0x8200] = (496 << 7) | 1;
        video.render(ACTIVE_START, &sprite, &[], &[0; 65536]);
        assert_eq!(video.pixels[..8], [0xff0000ff; 8]);
        assert_eq!(video.pixels[8], 0xff000000);
    }

    #[test]
    fn vertical_shrink_uses_the_selected_zoom_rom_rows() {
        let mut video = Video::default();
        video.palette_write(2, 0x4f00);
        video.palette_write(4, 0x20f0);
        // Source line 1 is empty. The chosen table maps output line 1 to line 2.
        let mut sprite = [0; 128];
        sprite[64] = 1;
        sprite[64 + 2 * 4 + 2] = 1;
        let mut zoom = [0; 65536];
        zoom[0x7f01] = 2;
        zoom[0xff01] = 1;
        video.vram[0x8000] = 0x0f7f;
        video.vram[0x8200] = (496 << 7) | 1;
        video.render(ACTIVE_START, &sprite, &[], &zoom);
        video.render(ACTIVE_START + 1, &sprite, &[], &zoom);
        assert_eq!(video.pixels[0], 0xff0000ff);
        assert_eq!(video.pixels[WIDTH], 0xff00ff00);
    }
}
