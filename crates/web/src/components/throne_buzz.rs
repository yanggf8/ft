//! 蒼蠅的嗡嗡聲（2026-12-03 站長：聲音照建議加）。
//!
//! Web Audio 即時合成（不載音檔）：鋸齒波＋高八度三角波 → 低通 → 左右聲像（跟著蒼蠅 x）→ 音量。
//! 瀏覽器自動播放政策：`AudioContext` 只在使用者第一次按下（pointerdown／keydown）時建立；
//! 之前完全無聲。音量很小，飛得快、離吉祥物近時大聲一點；停下來就靜音。
//! 頁面切到背景時暫停（rAF 停了，音量不會再被更新，不暫停會一直嗡）；靜音開關（`.throne-sound`）關掉時也暫停。

use web_sys::{
    AudioContext, AudioContextState, BiquadFilterType, GainNode, OscillatorNode, OscillatorType,
    StereoPannerNode,
};

/// 音量上限（0..1）：背景小聲，不搶戲。
const MAX_VOL: f32 = 0.035;

pub struct Buzz {
    ctx: AudioContext,
    osc: OscillatorNode,
    osc2: OscillatorNode,
    pan: StereoPannerNode,
    gain: GainNode,
}

impl Buzz {
    /// 只能在使用者手勢的事件處理裡呼叫（否則瀏覽器讓它停在 suspended）。
    pub fn new() -> Option<Self> {
        let ctx = AudioContext::new().ok()?;
        let osc = ctx.create_oscillator().ok()?;
        osc.set_type(OscillatorType::Sawtooth);
        osc.frequency().set_value(190.0);
        let osc2 = ctx.create_oscillator().ok()?;
        osc2.set_type(OscillatorType::Triangle);
        osc2.frequency().set_value(383.0);
        let g2 = ctx.create_gain().ok()?;
        g2.gain().set_value(0.35);
        let filter = ctx.create_biquad_filter().ok()?;
        filter.set_type(BiquadFilterType::Lowpass);
        filter.frequency().set_value(1500.0);
        let pan = ctx.create_stereo_panner().ok()?;
        let gain = ctx.create_gain().ok()?;
        gain.gain().set_value(0.0);
        osc.connect_with_audio_node(&filter).ok()?;
        osc2.connect_with_audio_node(&g2).ok()?;
        g2.connect_with_audio_node(&filter).ok()?;
        filter.connect_with_audio_node(&pan).ok()?;
        pan.connect_with_audio_node(&gain).ok()?;
        gain.connect_with_audio_node(&ctx.destination()).ok()?;
        osc.start().ok()?;
        osc2.start().ok()?;
        Some(Buzz {
            ctx,
            osc,
            osc2,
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

    /// level 0..1（0＝無聲）、freq 赫茲、pan -1..1。用 setTargetAtTime 平滑，不會爆音。
    pub fn set(&self, level: f64, freq: f64, pan: f64) {
        let now = self.ctx.current_time();
        let _ =
            self.gain
                .gain()
                .set_target_at_time(level.clamp(0.0, 1.0) as f32 * MAX_VOL, now, 0.06);
        let _ = self
            .osc
            .frequency()
            .set_target_at_time(freq as f32, now, 0.04);
        let _ = self
            .osc2
            .frequency()
            .set_target_at_time((freq * 2.0 + 3.0) as f32, now, 0.04);
        let _ = self
            .pan
            .pan()
            .set_target_at_time(pan.clamp(-1.0, 1.0) as f32, now, 0.05);
    }

    pub fn close(&self) {
        let _ = self.ctx.close();
    }
}
