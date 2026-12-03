//! 首頁月亮王座的蒼蠅（2026-12-03 站長：吉祥物要更生動）。
//!
//! 一隻蒼蠅從遠方的小點（透視：大小＝1／距離）沿隨機路線飛近，越接近落點越慢，漸漸停在王座上的某處；吉祥物的頭（只轉水平）
//! 與眼珠（在眼眶裡左右移）一路跟著蒼蠅，蒼蠅停好之後點頭示意。停一會兒就飛走，過一陣子再換路線飛進來。
//!
//! 一個 requestAnimationFrame 迴圈：每格先讀尺寸（上一格已繪製完，不會強制重排）、再寫——
//! 蒼蠅用 `transform`，吉祥物用 `.throne` 上的 CSS 變數 `--yaw`（度）／`--look`（-1..1）／`--nod`（層框 %），
//! 由 style.css `.throne-head`／`.stack-cell-c` 套用。座標以舞台寬為單位、原點在舞台左上，視窗縮放不會跑位。
//! 減少動態效果或睡著時不啟動（頭停在正前方）。純裝飾。
//! 聲音（`throne_buzz.rs`）：使用者第一次按下頁面後才有，飛的時候小聲嗡嗡、停下就安靜；`muted` 由王座下的開關控制。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use super::throne_buzz::Buzz;
use super::throne_stacks::{THRONE_HEAD_ORIGIN, THRONE_HEAD_TURN, THRONE_STAGE_H};

/// 蒼蠅可以停的地方：(舞台寬 x%, 舞台高 y%（由上往下）, 距離 D)。椅背頂框、椅背兩側框（最遠）、扶手頂、
/// 底座邊（最近）——都是王座的石面或底座，不停在貓身上。對照 `scripts/sprite-stack/throne.py` 的王座外形；改造型要重看。
const PERCHES: [(f64, f64, f64); 9] = [
    (50.0, 3.0, 1.08),
    (34.0, 5.5, 1.08),
    (66.0, 5.5, 1.08),
    (13.5, 30.0, 1.05),
    (87.0, 33.0, 1.05),
    (21.5, 53.0, 0.95),
    (79.0, 54.0, 0.95),
    (12.0, 80.0, 0.86),
    (88.0, 80.0, 0.86),
];

/// 透視（2026-12-03 站長：要從小點開始變大，不然像在地上爬）：世界座標 (X, Y, D)，D＝離鏡頭的距離，
/// 王座那個平面 D＝1（舞台座標＝世界座標）。投影：螢幕＝消失點 V＋(世界−V)／D，大小＝1／D。
/// 消失點在王座頂上方，遠處的蒼蠅是那附近的一個小點。
const VANISH: (f64, f64) = (0.5, -0.06);
/// 飛進來的起點距離（約 2px 的小點）、飛遠消失的距離、最近（貼鏡頭）。
const D_FAR: f64 = 11.0;
const D_GONE: f64 = 10.0;
const D_NEAR: f64 = 0.4;
/// 地面在王座平面上的螢幕高度（舞台高比例）：影子投在世界的地面 Y＝這裡。
const GROUND_AT_THRONE: f64 = 0.82;

/// 飛行速度上限（每單位距離的世界單位／秒：越遠走越快，螢幕上看起來速度一致）與轉向力。
const MAX_SPEED: f64 = 0.95;
const STEER: f64 = 4.2;
/// 點頭：停好後多久開始（秒）、兩下的長度（秒）、幅度（頭頂往前低的層框 %）。
const NOD_DELAY: f64 = 0.35;
const NOD_LEN: f64 = 1.3;
const NOD_DEPTH: f64 = 7.0;

/// 自我排程的 rAF 閉包（卸載時清空以斷開循環引用）。
type TickSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

fn rnd() -> f64 {
    js_sys::Math::random()
}

fn rnd_in(a: f64, b: f64) -> f64 {
    a + (b - a) * rnd()
}

/// 世界 → 螢幕（舞台寬單位）。
fn project(x: f64, y: f64, d: f64) -> (f64, f64) {
    (VANISH.0 + (x - VANISH.0) / d, VANISH.1 + (y - VANISH.1) / d)
}

/// 螢幕（在距離 d）→ 世界。
fn unproject(sx: f64, sy: f64, d: f64) -> (f64, f64, f64) {
    (
        VANISH.0 + (sx - VANISH.0) * d,
        VANISH.1 + (sy - VANISH.1) * d,
        d,
    )
}

fn ground_world() -> f64 {
    GROUND_AT_THRONE * THRONE_STAGE_H as f64
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// 不在畫面上，等到這個時間（秒）再飛進來
    Away(f64),
    /// 飛向航點；最後一個航點是落點
    Flying,
    /// 停著：從這個時間（秒）開始、到這個時間飛走
    Landed(f64, f64),
    /// 飛走（飛回遠方縮成小點，或從邊上飛出去）
    Leaving,
}

struct Fly {
    phase: Phase,
    /// 世界位置 (X, Y, D) 與速度
    w: (f64, f64, f64),
    v: (f64, f64, f64),
    /// 航點（世界座標）
    waypoints: Vec<(f64, f64, f64)>,
    /// 落點（世界座標；影子最後收攏到這裡）
    perch: (f64, f64, f64),
    /// 上一格的螢幕位置（算朝向）
    last_screen: (f64, f64),
    /// 停著時的朝向（度）
    rest_angle: f64,
    angle: f64,
    yaw: f64,
    look: f64,
    last_t: Option<f64>,
}

/// 活動區（舞台寬單位、螢幕座標）：左、上、右、下。
#[derive(Clone, Copy)]
struct Zone {
    l: f64,
    t: f64,
    r: f64,
    b: f64,
}

impl Zone {
    /// 途中航點：螢幕上活動區內隨機一點、距離在近（0.45）到遠（2.6）之間（對數均勻，近遠都常見）。
    fn inner_point(self) -> (f64, f64, f64) {
        let d = 0.45 * (2.6f64 / 0.45).powf(rnd());
        unproject(
            rnd_in(self.l + 0.05, self.r - 0.05),
            rnd_in(self.t + 0.05, self.b * 0.75),
            d,
        )
    }

    /// 從邊上飛出去的終點（螢幕外、中近距離）。
    fn exit_point(self) -> (f64, f64, f64) {
        let d = rnd_in(0.6, 1.4);
        let m = 0.15;
        let (sx, sy) = match (rnd() * 3.0) as u32 {
            0 => (self.l - m, rnd_in(self.t, self.b * 0.7)),
            1 => (self.r + m, rnd_in(self.t, self.b * 0.7)),
            _ => (rnd_in(self.l, self.r), self.t - m),
        };
        unproject(sx, sy, d)
    }

    fn outside(self, (x, y): (f64, f64)) -> bool {
        let m = 0.08;
        x < self.l - m || x > self.r + m || y < self.t - m || y > self.b + m
    }
}

impl Fly {
    fn new(now: f64) -> Self {
        Fly {
            phase: Phase::Away(now + rnd_in(1.2, 3.0)),
            w: (VANISH.0, VANISH.1, D_FAR),
            v: (0.0, 0.0, 0.0),
            waypoints: Vec::new(),
            perch: (0.5, 0.0, 1.0),
            last_screen: (VANISH.0, VANISH.1),
            rest_angle: 0.0,
            angle: 0.0,
            yaw: 0.0,
            look: 0.0,
            last_t: None,
        }
    }

    /// 從遠方的小點飛進來：起點在消失點附近（隨機偏一點）、距離 D_FAR。
    fn start_flight(&mut self, zone: Zone) {
        self.w = unproject(
            VANISH.0 + rnd_in(-0.55, 0.55),
            VANISH.1 + rnd_in(-0.05, 0.12),
            D_FAR,
        );
        self.v = (0.0, 0.0, -MAX_SPEED * D_FAR * 0.5);
        self.last_screen = self.screen();
        let (px, py, pd) = PERCHES[(rnd() * PERCHES.len() as f64) as usize % PERCHES.len()];
        let perch = unproject(
            px / 100.0 + rnd_in(-0.015, 0.015),
            py / 100.0 * THRONE_STAGE_H as f64,
            pd,
        );
        self.perch = perch;
        let n = 1 + (rnd() * 3.0) as usize;
        self.waypoints = (0..n).map(|_| zone.inner_point()).collect();
        // 六成的航線途中會先衝到鏡頭前晃一下（最大、最近），再去降落
        if rnd() < 0.6 {
            let i = (rnd() * self.waypoints.len() as f64) as usize;
            let (sx, sy) = project(
                self.waypoints[i].0,
                self.waypoints[i].1,
                self.waypoints[i].2,
            );
            self.waypoints[i] = unproject(sx, sy, rnd_in(0.45, 0.65));
        }
        self.waypoints.push(perch);
        self.rest_angle = rnd_in(-50.0, 50.0);
        self.phase = Phase::Flying;
    }

    /// 飛走：一半飛回遠方縮成小點，一半從邊上飛出去。
    fn start_leaving(&mut self, zone: Zone) {
        let last = if rnd() < 0.5 {
            unproject(
                VANISH.0 + rnd_in(-0.5, 0.5),
                VANISH.1 + rnd_in(-0.05, 0.1),
                D_FAR + 2.0,
            )
        } else {
            zone.exit_point()
        };
        self.waypoints = vec![zone.inner_point(), last];
        self.v = (rnd_in(-0.3, 0.3), -0.5, rnd_in(-0.2, 0.4));
        self.phase = Phase::Leaving;
    }

    fn screen(&self) -> (f64, f64) {
        project(self.w.0, self.w.1, self.w.2)
    }

    /// 推進一格；回傳此刻的點頭量（層框 %）。
    fn step(&mut self, t: f64, dt: f64, zone: Zone) -> f64 {
        match self.phase {
            Phase::Away(until) => {
                if t >= until {
                    self.start_flight(zone);
                }
                0.0
            }
            Phase::Landed(since, until) => {
                if t >= until {
                    self.start_leaving(zone);
                }
                let k = (t - since - NOD_DELAY) / NOD_LEN;
                if (0.0..1.0).contains(&k) {
                    // 兩下：第二下小一點
                    let s = (k * 2.0 * std::f64::consts::PI).sin().abs();
                    NOD_DEPTH * s * s * if k < 0.5 { 1.0 } else { 0.65 }
                } else {
                    0.0
                }
            }
            Phase::Flying | Phase::Leaving => {
                self.fly(t, dt, zone);
                0.0
            }
        }
    }

    fn fly(&mut self, t: f64, dt: f64, zone: Zone) {
        let landing = self.phase == Phase::Flying && self.waypoints.len() == 1;
        let Some(&wp) = self.waypoints.first() else {
            return;
        };
        let (dx, dy, dd) = (wp.0 - self.w.0, wp.1 - self.w.1, wp.2 - self.w.2);
        let dist = dx.hypot(dy).hypot(dd).max(1e-6);
        // 遠處走得快（螢幕上速度差不多），但比等比慢一些——從小點飛近約 3.5 秒，看得出由小變大；
        // 越接近落點越慢（漸漸停下）
        let d = self.w.2;
        let reach = if d > 1.0 {
            1.0 + (d - 1.0) * 0.55
        } else {
            d.max(0.6)
        };
        let speed = if landing {
            MAX_SPEED * reach * (dist / 0.35).min(1.0)
        } else {
            MAX_SPEED * reach
        };
        let want = (dx / dist * speed, dy / dist * speed, dd / dist * speed);
        let jitter = reach
            * if landing {
                (dist / 0.35).min(1.0) * 2.5
            } else {
                5.0
            };
        self.v.0 += ((want.0 - self.v.0) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.v.1 += ((want.1 - self.v.1) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.v.2 += ((want.2 - self.v.2) * STEER + rnd_in(-jitter, jitter) * 0.5) * dt;
        self.w.0 += self.v.0 * dt;
        self.w.1 += self.v.1 * dt;
        self.w.2 = (self.w.2 + self.v.2 * dt).clamp(D_NEAR, D_FAR + 3.0);
        let s = self.screen();
        let (sdx, sdy) = (s.0 - self.last_screen.0, s.1 - self.last_screen.1);
        if sdx.hypot(sdy) > 0.0015 {
            self.angle = sdy.atan2(sdx).to_degrees() + 90.0;
        }
        self.last_screen = s;
        let arrive = if landing { 0.006 } else { 0.12 * reach };
        if landing {
            if dist < arrive && self.v.0.hypot(self.v.1).hypot(self.v.2) < 0.05 {
                self.w = wp;
                self.v = (0.0, 0.0, 0.0);
                self.waypoints.clear();
                self.phase = Phase::Landed(t, t + rnd_in(4.5, 7.5));
            }
        } else if dist < arrive && self.waypoints.len() > 1 {
            self.waypoints.remove(0);
        }
        if self.phase == Phase::Leaving && (self.w.2 > D_GONE + 1.5 || zone.outside(s)) {
            self.phase = Phase::Away(t + rnd_in(7.0, 15.0));
        }
    }

    /// 遠處淡入／淡出（D_GONE 以外漸漸看不到）。
    fn alpha(&self) -> f64 {
        if !self.visible() {
            return 0.0;
        }
        ((D_GONE + 1.5 - self.w.2) / 2.5).clamp(0.0, 1.0)
    }

    /// 地面影子（螢幕座標）：(x, y, 不透明度, 倍率)。照同一套透視投到地面；飛得越高越淡越散、越遠越淡；
    /// 最後一段往落點收攏，停好後貼在腳下。
    fn shadow(&self) -> (f64, f64, f64, f64) {
        let d = self.w.2;
        let g = ground_world();
        let h = (g - self.w.1).max(0.0);
        let (mut x, mut y) = project(self.w.0, g, d);
        let mut a = (0.32 * (1.0 - (h / 0.9).min(1.0)) + 0.05) * (2.0 / d).min(1.0);
        let landing = self.phase == Phase::Flying && self.waypoints.len() == 1;
        let landed = matches!(self.phase, Phase::Landed(..));
        if landing || landed {
            let (px, py, pd) = self.perch;
            let dist = (px - self.w.0).hypot(py - self.w.1).hypot(pd - d);
            let b = if landed {
                1.0
            } else {
                (1.0 - dist / 0.45).clamp(0.0, 1.0)
            };
            let (fx, fy) = self.screen();
            let (tx, ty) = (fx + 0.006, fy + 0.02 / d);
            x += (tx - x) * b;
            y += (ty - y) * b;
            a += (0.3 - a) * b;
        }
        (x, y, a * self.alpha(), (1.0 + 0.6 * (h / 0.9).min(1.0)) / d)
    }

    fn visible(&self) -> bool {
        !matches!(self.phase, Phase::Away(_))
    }
}

pub(super) fn reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}

/// 蒼蠅本身（像素風 SVG：身體、紅眼、兩片會拍的翅膀）。`zone_ref` 是活動區（CSS `.throne-flyzone`，
/// 舞台的子元素，已 overflow 裁切）、`stage_ref` 是 `.throne`（寫入 `--yaw`／`--look`／`--nod`）。
#[component]
pub fn ThroneFly(
    stage_ref: NodeRef<leptos::html::Div>,
    zone_ref: NodeRef<leptos::html::Div>,
    /// 蒼蠅聲靜音（王座下的開關）
    muted: RwSignal<bool>,
) -> impl IntoView {
    let fly_ref = NodeRef::<leptos::html::Div>::new();
    let shadow_ref = NodeRef::<leptos::html::Div>::new();
    // on_cleanup 要求 Send：用原子旗標（wasm 單執行緒，等同 Cell）。卸載後由下一格 rAF 收拾
    // （拿掉事件監聽、關掉 AudioContext）——所以卸載時不取消 rAF。
    let alive = Arc::new(AtomicBool::new(true));

    Effect::new({
        let alive = alive.clone();
        move |_| {
            let (Some(stage), Some(zone_el), Some(fly_el), Some(shadow_el)) = (
                stage_ref.get(),
                zone_ref.get(),
                fly_ref.get(),
                shadow_ref.get(),
            ) else {
                return;
            };
            if reduced_motion() {
                return;
            }
            let Some(win) = web_sys::window() else {
                return;
            };
            let state = Rc::new(RefCell::new(None::<Fly>));
            // 聲音：第一次按下（滑鼠／觸控／鍵盤）才建立 AudioContext（自動播放政策）
            let buzz: Rc<RefCell<Option<Buzz>>> = Rc::new(RefCell::new(None));
            let on_gesture: Closure<dyn FnMut()> = Closure::new({
                let buzz = buzz.clone();
                move || {
                    let mut b = buzz.borrow_mut();
                    if b.is_none() {
                        *b = Buzz::new();
                    }
                }
            });
            for ev in ["pointerdown", "keydown"] {
                let _ =
                    win.add_event_listener_with_callback(ev, on_gesture.as_ref().unchecked_ref());
            }
            let doc = win.document();
            let tick: TickSlot = Rc::new(RefCell::new(None));
            let tick2 = tick.clone();
            let alive = alive.clone();
            let win2 = win.clone();
            let mut on_gesture = Some(on_gesture);
            *tick.borrow_mut() = Some(Closure::new(move |ms: f64| {
                if !alive.load(Ordering::Relaxed) {
                    // 元件已卸載：拿掉監聽、關聲音、斷開閉包自我引用，讓它被回收
                    if let Some(g) = on_gesture.take() {
                        for ev in ["pointerdown", "keydown"] {
                            let _ = win2.remove_event_listener_with_callback(
                                ev,
                                g.as_ref().unchecked_ref(),
                            );
                        }
                    }
                    if let Some(b) = buzz.borrow_mut().take() {
                        b.close();
                    }
                    tick2.borrow_mut().take();
                    return;
                }
                let t = ms / 1000.0;
                let mut st = state.borrow_mut();
                let fly = st.get_or_insert_with(|| Fly::new(t));
                // 先讀尺寸（舞台寬為單位）
                let sw = stage.offset_width() as f64;
                if sw > 0.0 {
                    // 活動區是舞台的子元素（以 left/top 置中，不用 transform，offsetLeft 才準）
                    let ox = -(zone_el.offset_left() as f64);
                    let oy = -(zone_el.offset_top() as f64);
                    let zw = zone_el.client_width() as f64;
                    let zh = zone_el.client_height() as f64;
                    let zone = Zone {
                        l: -ox / sw,
                        t: -oy / sw,
                        r: (zw - ox) / sw,
                        b: (zh - oy) / sw,
                    };
                    let dt = fly.last_t.map_or(0.0, |lt| (t - lt).clamp(0.0, 0.05));
                    fly.last_t = Some(t);
                    let nod = fly.step(t, dt, zone);

                    // 頭（只轉水平）與眼珠跟著蒼蠅；蒼蠅不在時慢慢回正
                    let head_x = THRONE_HEAD_ORIGIN.0 as f64 / 100.0;
                    let (fsx, fsy) = fly.screen();
                    // 遠處的小點還不太注意，飛近了才轉頭盯著
                    let attention = ((5.0 - fly.w.2) / 3.0).clamp(0.0, 1.0);
                    let (yaw_to, look_to, rate) = if fly.visible() && attention > 0.0 {
                        let dx = fsx - head_x;
                        (
                            -(dx / 0.6).clamp(-1.0, 1.0) * THRONE_HEAD_TURN as f64 * attention,
                            (dx / 0.3).clamp(-1.0, 1.0) * attention,
                            1.0,
                        )
                    } else {
                        (0.0, 0.0, 0.35)
                    };
                    fly.yaw += (yaw_to - fly.yaw) * (1.0 - (-dt * 3.5 * rate).exp());
                    fly.look += (look_to - fly.look) * (1.0 - (-dt * 10.0 * rate).exp());

                    // 再寫
                    let s = web_sys::HtmlElement::style(&stage);
                    let _ = s.set_property("--yaw", &format!("{:.2}", fly.yaw));
                    let _ = s.set_property("--look", &format!("{:.3}", fly.look));
                    let _ = s.set_property("--nod", &format!("{nod:.2}"));
                    let landed = matches!(fly.phase, Phase::Landed(..));
                    let angle = if landed { fly.rest_angle } else { fly.angle };
                    // 飛行時：懸停般上下浮動＋高頻抖動（嗡嗡感），幅度隨距離縮小；停著不動
                    let d = fly.w.2;
                    let (bx, by) = if landed {
                        (0.0, 0.0)
                    } else {
                        (
                            (t * 53.0).sin() * 0.004 / d,
                            ((t * 41.0).cos() * 0.004 + (t * 6.5).sin() * 0.012) / d,
                        )
                    };
                    let px = ox + (fsx + bx) * sw;
                    let py = oy + (fsy + by) * sw;
                    // 透視：大小＝1／D（遠處至少留一個小點）、貼近鏡頭時失焦
                    let sc = (1.0 / d).max(0.1);
                    let blur = ((0.75 - d) * 8.0).max(0.0);
                    let fs = web_sys::HtmlElement::style(&fly_el);
                    let _ = fs.set_property(
                        "transform",
                        &format!(
                            "translate({px:.1}px,{py:.1}px) rotate({angle:.1}deg) scale({sc:.3})"
                        ),
                    );
                    let _ = fs.set_property(
                        "filter",
                        &if blur > 0.05 {
                            format!("blur({blur:.2}px)")
                        } else {
                            String::new()
                        },
                    );
                    let _ = fs.set_property("opacity", &format!("{:.3}", fly.alpha()));
                    // 地面影子
                    let (hx, hy, ha, hs) = fly.shadow();
                    let hs_style = web_sys::HtmlElement::style(&shadow_el);
                    let _ = hs_style.set_property(
                        "transform",
                        &format!(
                            "translate({:.1}px,{:.1}px) scale({hs:.3})",
                            ox + hx * sw,
                            oy + hy * sw
                        ),
                    );
                    let _ = hs_style.set_property("opacity", &format!("{ha:.3}"));
                    let _ = fly_el.set_attribute("data-landed", if landed { "1" } else { "0" });

                    // 嗡嗡聲：飛的時候才有，越快越高越大聲、離吉祥物近大聲一點，左右聲像跟著蒼蠅
                    if let Some(b) = buzz.borrow().as_ref() {
                        let hidden = doc.as_ref().is_some_and(|d| d.hidden());
                        let on = !hidden && !muted.try_get_untracked().unwrap_or(true);
                        b.set_running(on);
                        if on {
                            let flying = fly.visible() && !landed;
                            let sp = (fly.v.0.hypot(fly.v.1).hypot(fly.v.2)
                                / (MAX_SPEED * d.max(0.6)))
                            .min(1.2);
                            // 聲音大小跟距離走（1／D）：遠處的小點幾乎聽不到，衝到鏡頭前最大聲
                            let near = (0.8 / d).min(1.0);
                            let level = if flying {
                                (0.35 + 0.65 * sp.min(1.0)) * (0.4 + 0.6 * near)
                            } else {
                                0.0
                            };
                            let freq = 175.0 + 55.0 * sp + rnd_in(-6.0, 6.0);
                            b.set(level, freq, (fsx - 0.5) / 0.8);
                        }
                    }
                }
                drop(st);
                if let Some(cb) = tick2.borrow().as_ref() {
                    let _ = win2.request_animation_frame(cb.as_ref().unchecked_ref());
                }
            }));
            let started = tick
                .borrow()
                .as_ref()
                .map(|cb| win.request_animation_frame(cb.as_ref().unchecked_ref()));
            drop(started);
        }
    });

    on_cleanup(move || alive.store(false, Ordering::Relaxed));

    view! {
      <div class="throne-fly-shadow" node_ref=shadow_ref></div>
      <div class="throne-fly" node_ref=fly_ref data-landed="0">
        <svg viewBox="0 0 9 11" shape-rendering="crispEdges">
          <g class="throne-fly-wing throne-fly-wing-l">
            <rect x="0" y="2" width="3" height="5" />
            <rect x="1" y="7" width="2" height="1" />
          </g>
          <g class="throne-fly-wing throne-fly-wing-r">
            <rect x="6" y="2" width="3" height="5" />
            <rect x="6" y="7" width="2" height="1" />
          </g>
          <rect class="throne-fly-body" x="3" y="2" width="3" height="8" />
          <rect class="throne-fly-body" x="4" y="10" width="1" height="1" />
          <rect class="throne-fly-eye" x="2" y="0" width="2" height="2" />
          <rect class="throne-fly-eye" x="5" y="0" width="2" height="2" />
          <rect class="throne-fly-body" x="4" y="1" width="1" height="1" />
        </svg>
      </div>
    }
}
