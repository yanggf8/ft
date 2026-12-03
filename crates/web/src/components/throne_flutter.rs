//! 蝙蝠的振翅聲與吱吱聲（2026-12-03 站長：聲音照建議加；同日蒼蠅換成蝙蝠）。
//!
//! Web Audio 即時合成（不載音檔）：
//! - 振翅：一段白噪音循環 → 帶通（翅膀撲風的「撲撲」）→ 拍翅包絡（正弦 LFO 調音量，頻率＝
//!   `FLAP_HZ`，與 style.css `.throne-bat-wing` 的拍翅週期一致）→ 左右聲像 → 總音量。
//! - 吱吱：剛停好時兩聲短促上滑的正弦波。
//!
//! 瀏覽器自動播放政策：`AudioContext` 只在使用者第一次按下（pointerdown／keydown）時建立；之前完全無聲。
//! 頁面切到背景時暫停（rAF 停了，音量不會再被更新）；靜音開關（`.throne-sound`）關掉時也暫停。

use web_sys::{
    AudioBufferSourceNode, AudioContext, AudioContextState, BiquadFilterType, GainNode,
    OscillatorType, StereoPannerNode,
};

/// 振翅音量上限與吱吱音量（0..1）：背景小聲，不搶戲。
const MAX_VOL: f32 = 0.09;
const CHIRP_VOL: f32 = 0.025;
/// 拍翅頻率（赫茲）＝ style.css `.throne-bat-wing` 動畫一個來回 120ms。
const FLAP_HZ: f32 = 1000.0 / 120.0;

pub struct Flutter {
    ctx: AudioContext,
    _noise: AudioBufferSourceNode,
    pan: StereoPannerNode,
    gain: GainNode,
}

impl Flutter {
    /// 只能在使用者手勢的事件處理裡呼叫（否則瀏覽器讓它停在 suspended）。
    pub fn new() -> Option<Self> {
        let ctx = AudioContext::new().ok()?;
        // 1 秒白噪音循環
        let rate = ctx.sample_rate();
        let len = rate as u32;
        let buf = ctx.create_buffer(1, len, rate).ok()?;
        let data: Vec<f32> = (0..len)
            .map(|_| (js_sys::Math::random() * 2.0 - 1.0) as f32)
            .collect();
        buf.copy_to_channel(&data, 0).ok()?;
        let noise = ctx.create_buffer_source().ok()?;
        noise.set_buffer(Some(&buf));
        noise.set_loop(true);
        // 撲風：帶通 700Hz 上下
        let band = ctx.create_biquad_filter().ok()?;
        band.set_type(BiquadFilterType::Bandpass);
        band.frequency().set_value(700.0);
        band.q().set_value(0.9);
        // 拍翅包絡：amp.gain＝0.5＋0.5·sin(2π·FLAP_HZ·t)
        let amp = ctx.create_gain().ok()?;
        amp.gain().set_value(0.5);
        let lfo = ctx.create_oscillator().ok()?;
        lfo.set_type(OscillatorType::Sine);
        lfo.frequency().set_value(FLAP_HZ);
        let lfo_depth = ctx.create_gain().ok()?;
        lfo_depth.gain().set_value(0.5);
        lfo.connect_with_audio_node(&lfo_depth).ok()?;
        lfo_depth.connect_with_audio_param(&amp.gain()).ok()?;
        let pan = ctx.create_stereo_panner().ok()?;
        let gain = ctx.create_gain().ok()?;
        gain.gain().set_value(0.0);
        noise.connect_with_audio_node(&band).ok()?;
        band.connect_with_audio_node(&amp).ok()?;
        amp.connect_with_audio_node(&pan).ok()?;
        pan.connect_with_audio_node(&gain).ok()?;
        gain.connect_with_audio_node(&ctx.destination()).ok()?;
        noise.start().ok()?;
        lfo.start().ok()?;
        Some(Flutter {
            ctx,
            _noise: noise,
            pan,
            gain,
        })
    }

    /// 執行中或暫停：靜音、背景頁時暫停，其餘時候執行。
    pub fn set_running(&self, on: bool) {
        let running = self.ctx.state() == AudioContextState::Running;
        if on && !running {
            let _ = self.ctx.resume();
        } else if !on && running {
            let _ = self.ctx.suspend();
        }
    }

    /// level 0..1（0＝無聲）、pan -1..1。用 setTargetAtTime 平滑，不會爆音。
    pub fn set(&self, level: f64, pan: f64) {
        let now = self.ctx.current_time();
        let _ =
            self.gain
                .gain()
                .set_target_at_time(level.clamp(0.0, 1.0) as f32 * MAX_VOL, now, 0.08);
        let _ = self
            .pan
            .pan()
            .set_target_at_time(pan.clamp(-1.0, 1.0) as f32, now, 0.05);
    }

    /// 吱吱兩聲（每聲 70ms、2.8→4.4kHz 上滑），音量 0..1。
    pub fn chirp(&self, level: f64) {
        let now = self.ctx.current_time();
        let vol = level.clamp(0.0, 1.0) as f32 * CHIRP_VOL;
        for k in 0..2 {
            let t0 = now + 0.02 + k as f64 * 0.13;
            let (Ok(osc), Ok(env)) = (self.ctx.create_oscillator(), self.ctx.create_gain()) else {
                return;
            };
            osc.set_type(OscillatorType::Sine);
            let f = osc.frequency();
            let _ = f.set_value_at_time(2800.0, t0);
            let _ = f.exponential_ramp_to_value_at_time(4400.0, t0 + 0.07);
            let g = env.gain();
            let _ = g.set_value_at_time(0.0, t0);
            let _ = g.linear_ramp_to_value_at_time(vol, t0 + 0.01);
            let _ = g.linear_ramp_to_value_at_time(0.0, t0 + 0.07);
            if osc.connect_with_audio_node(&env).is_err()
                // 直接接輸出：停著時振翅總音量是 0，吱吱聲不能走那條
                || env.connect_with_audio_node(&self.ctx.destination()).is_err()
            {
                return;
            }
            let _ = osc.start_with_when(t0);
            let _ = osc.stop_with_when(t0 + 0.08);
        }
    }

    pub fn close(&self) {
        let _ = self.ctx.close();
    }
}
