use neogeo_core::rom::{Bios, Cartridge, Mode};
use neogeo_core::{Input, MASTER_PER_FRAME, Machine, SAMPLE_RATE};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Player(Machine);

fn js_error(error: impl std::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

#[wasm_bindgen]
impl Player {
    #[wasm_bindgen(constructor)]
    pub fn new(cartridge: &[u8], bios: &[u8], mode: &str) -> Result<Player, JsError> {
        let mode = Mode::parse(mode).map_err(js_error)?;
        let bios = Bios::load(bios, mode).map_err(js_error)?;
        let cartridge = Cartridge::load(cartridge).map_err(js_error)?;
        Machine::new(cartridge, bios).map(Self).map_err(js_error)
    }

    pub fn frame_ms(&self) -> f64 {
        f64::from(MASTER_PER_FRAME) * 1000.0 / f64::from(self.0.master_hz())
    }
    pub fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }
    pub fn frame(&self) -> u64 {
        self.0.frame()
    }
    pub fn framebuffer(&self) -> Vec<u32> {
        self.0.framebuffer().into()
    }
    pub fn audio(&self) -> Vec<i16> {
        self.0.audio().into()
    }
    pub fn work_prefix(&self) -> Vec<u8> {
        self.0.work_ram()[..16].into()
    }

    pub fn cartridge_id(&self) -> String {
        self.0
            .cartridge_identity()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub fn bios_id(&self) -> String {
        self.0
            .bios_identity()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub fn run_frame(&mut self, p1: u8, p2: u8, starts: u8, cabinet: u8) -> Result<(), JsError> {
        self.0
            .run_frame(Input {
                players: [p1, p2],
                starts,
                cabinet,
            })
            .map_err(js_error)
    }

    pub fn reset(&mut self) -> Result<(), JsError> {
        self.0.reset().map_err(js_error)
    }
    pub fn card(&self) -> Vec<u8> {
        self.0.card().into()
    }
    pub fn backup(&self) -> Vec<u8> {
        self.0.backup().unwrap_or_default().into()
    }
    pub fn set_card(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.0.set_card(bytes).map_err(js_error)
    }
    pub fn set_backup(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.0.set_backup(bytes).map_err(js_error)
    }
    pub fn save_state(&self) -> Result<Vec<u8>, JsError> {
        self.0.save_state().map_err(js_error)
    }
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.0.load_state(bytes).map_err(js_error)
    }
}

#[wasm_bindgen(js_name = validateBios)]
pub fn validate_bios(data: &[u8], mode: &str) -> Result<(), JsError> {
    Bios::load(data, Mode::parse(mode).map_err(js_error)?)
        .map(|_| ())
        .map_err(js_error)
}
