//! 首頁月亮王座的蒼蠅（2026-12-03 站長：吉祥物要更生動）。
//!
//! 一隻蒼蠅從隨機的邊、沿隨機路線飛進來，越接近落點越慢，漸漸停在王座上的某處；吉祥物的頭（只轉水平）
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

/// 蒼蠅可以停的地方（舞台寬 x%、舞台高 y%（由上往下）、深度 z）：椅背頂框、椅背兩側框（最後面）、扶手頂（中間）、
/// 底座邊（最前面）——都是王座的石面或底座，不停在貓身上。對照 `scripts/sprite-stack/throne.py` 的王座外形；改王座造型要重看。
const PERCHES: [(f64, f64, f64); 9] = [
    (50.0, 3.0, 0.05),
    (34.0, 5.5, 0.05),
    (66.0, 5.5, 0.05),
    (13.5, 30.0, 0.08),
    (87.0, 33.0, 0.08),
    (21.5, 53.0, 0.32),
    (79.0, 54.0, 0.32),
    (12.0, 80.0, 0.45),
    (88.0, 80.0, 0.45),
];

/// 深度 z（0＝椅背那麼遠、1＝貼近鏡頭）→ 顯示倍率：近大遠小，立體感主要靠它與地面影子。
pub(super) fn depth_scale(z: f64) -> f64 {
    0.75 + 1.1 * z.clamp(0.0, 1.0)
}

/// 深度 z 處的地面高度（舞台寬單位，由上往下）：椅背腳（後）到底座前緣（前）。影子投在這裡。
fn ground_y(z: f64) -> f64 {
    (0.74 + 0.24 * z.clamp(0.0, 1.0)) * THRONE_STAGE_H as f64
}

/// 飛行速度上限（舞台寬／秒）與轉向力。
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

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// 不在畫面上，等到這個時間（秒）再飛進來
    Away(f64),
    /// 飛向航點；最後一個航點是落點
    Flying,
    /// 停著：從這個時間（秒）開始、到這個時間飛走
    Landed(f64, f64),
    /// 飛出畫面
    Leaving,
}

struct Fly {
    phase: Phase,
    /// 位置與速度（舞台寬單位；y 往下）；z 深度（0 遠..1 近）與深度速度
    p: (f64, f64),
    v: (f64, f64),
    z: f64,
    vz: f64,
    /// 航點 (x, y, z)
    waypoints: Vec<(f64, f64, f64)>,
    /// 最後一段的落點（影子往這裡收攏）
    perch: (f64, f64, f64),
    /// 停著時的朝向（度）
    rest_angle: f64,
    angle: f64,
    yaw: f64,
    look: f64,
    last_t: Option<f64>,
}

/// 舞台外框（舞台寬單位）：蒼蠅活動區（左、上、右、下）。
#[derive(Clone, Copy)]
struct Zone {
    l: f64,
    t: f64,
    r: f64,
    b: f64,
}

impl Zone {
    /// 活動區外緣隨機一點（稍微在外面，飛進來時從邊上冒出）。
    fn edge_point(self) -> (f64, f64, f64) {
        let m = 0.08;
        let z = rnd_in(0.2, 1.0);
        match (rnd() * 3.0) as u32 {
            0 => (self.l - m, rnd_in(self.t, self.b * 0.7), z),
            1 => (self.r + m, rnd_in(self.t, self.b * 0.7), z),
            _ => (rnd_in(self.l, self.r), self.t - m, z),
        }
    }

    /// 途中航點：深度兩極化（常常衝向鏡頭或退到椅背前），遠近變化才明顯。
    fn inner_point(self) -> (f64, f64, f64) {
        let z = if rnd() < 0.5 {
            rnd_in(0.0, 0.3)
        } else {
            rnd_in(0.6, 1.0)
        };
        (
            rnd_in(self.l + 0.05, self.r - 0.05),
            rnd_in(self.t + 0.05, self.b * 0.75),
            z,
        )
    }

    fn outside(self, (x, y): (f64, f64)) -> bool {
        // 比 edge_point 的外推（0.08）近：飛到邊外的航點前就算離開，不會折返
        let m = 0.05;
        x < self.l - m || x > self.r + m || y < self.t - m || y > self.b + m
    }
}

impl Fly {
    fn new(now: f64) -> Self {
        Fly {
            phase: Phase::Away(now + rnd_in(1.2, 3.0)),
            p: (-1.0, -1.0),
            v: (0.0, 0.0),
            z: 0.5,
            vz: 0.0,
            waypoints: Vec::new(),
            perch: (0.5, 0.0, 0.0),
            rest_angle: 0.0,
            angle: 0.0,
            yaw: 0.0,
            look: 0.0,
            last_t: None,
        }
    }

    fn start_flight(&mut self, zone: Zone) {
        let (ex, ey, ez) = zone.edge_point();
        self.p = (ex, ey);
        self.z = ez;
        self.vz = 0.0;
        let (dx, dy) = (rnd_in(-0.3, 0.3), rnd_in(-0.1, 0.3));
        self.v = (
            (0.5 - self.p.0).signum() * 0.5 + dx,
            (0.3 - self.p.1).signum() * 0.2 + dy,
        );
        let (px, py, pz) = PERCHES[(rnd() * PERCHES.len() as f64) as usize % PERCHES.len()];
        let perch = (
            px / 100.0 + rnd_in(-0.015, 0.015),
            py / 100.0 * THRONE_STAGE_H as f64,
            pz,
        );
        self.perch = perch;
        let n = 2 + (rnd() * 3.0) as usize;
        self.waypoints = (0..n).map(|_| zone.inner_point()).collect();
        self.waypoints.push(perch);
        self.rest_angle = rnd_in(-50.0, 50.0);
        self.phase = Phase::Flying;
    }

    fn start_leaving(&mut self, zone: Zone) {
        self.waypoints = vec![zone.inner_point(), zone.edge_point()];
        self.v = (rnd_in(-0.3, 0.3), -0.4);
        self.vz = rnd_in(-0.2, 0.5);
        self.phase = Phase::Leaving;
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
        let (dx, dy, dz) = (wp.0 - self.p.0, wp.1 - self.p.1, wp.2 - self.z);
        let dist = dx.hypot(dy).hypot(dz).max(1e-6);
        // 越接近落點越慢（漸漸停下）；途中的航點全速、帶亂飛
        let speed = if landing {
            MAX_SPEED * (dist / 0.35).min(1.0)
        } else {
            MAX_SPEED
        };
        let want = (dx / dist * speed, dy / dist * speed, dz / dist * speed);
        let jitter = if landing {
            (dist / 0.35).min(1.0) * 2.5
        } else {
            5.0
        };
        self.v.0 += ((want.0 - self.v.0) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.v.1 += ((want.1 - self.v.1) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.vz += ((want.2 - self.vz) * STEER + rnd_in(-jitter, jitter) * 0.6) * dt;
        self.p.0 += self.v.0 * dt;
        self.p.1 += self.v.1 * dt;
        self.z = (self.z + self.vz * dt).clamp(-0.05, 1.1);
        let sp = self.v.0.hypot(self.v.1);
        if sp > 0.02 {
            self.angle = self.v.1.atan2(self.v.0).to_degrees() + 90.0;
        }
        if landing {
            if dist < 0.006 && sp < 0.05 {
                self.p = (wp.0, wp.1);
                self.z = wp.2;
                self.v = (0.0, 0.0);
                self.vz = 0.0;
                self.waypoints.clear();
                self.phase = Phase::Landed(t, t + rnd_in(4.5, 7.5));
            }
        } else if dist < 0.1 {
            self.waypoints.remove(0);
            if self.phase == Phase::Leaving && self.waypoints.is_empty() {
                self.waypoints.push(zone.edge_point());
            }
        }
        if self.phase == Phase::Leaving && zone.outside(self.p) {
            self.phase = Phase::Away(t + rnd_in(7.0, 15.0));
        }
    }

    /// 地面影子：(x, y, 不透明度, 倍率)。飛得越高（離地面越遠）影子越淡越散；
    /// 最後一段往落點收攏，停好後就貼在腳下。
    fn shadow(&self) -> (f64, f64, f64, f64) {
        let s = depth_scale(self.z);
        let g = ground_y(self.z);
        let h = (g - self.p.1).max(0.0);
        let (mut x, mut y) = (self.p.0, g);
        let mut a = 0.32 * (1.0 - (h / 0.9).min(1.0)) + 0.04;
        let landing = self.phase == Phase::Flying && self.waypoints.len() == 1;
        let landed = matches!(self.phase, Phase::Landed(..));
        if landing || landed {
            let (px, py, pz) = self.perch;
            let d = (px - self.p.0).hypot(py - self.p.1).hypot(pz - self.z);
            let b = if landed {
                1.0
            } else {
                (1.0 - d / 0.45).clamp(0.0, 1.0)
            };
            let (tx, ty) = (self.p.0 + 0.006, self.p.1 + 0.02 * s);
            x += (tx - x) * b;
            y += (ty - y) * b;
            a += (0.3 - a) * b;
        }
        (x, y, a, s * (1.0 + 0.6 * (h / 0.9).min(1.0)))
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
                    let (yaw_to, look_to, rate) = if fly.visible() {
                        let dx = fly.p.0 - head_x;
                        (
                            -(dx / 0.6).clamp(-1.0, 1.0) * THRONE_HEAD_TURN as f64,
                            (dx / 0.3).clamp(-1.0, 1.0),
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
                    // 飛行時加一點高頻抖動（嗡嗡感），停著不抖
                    let (bx, by) = if landed {
                        (0.0, 0.0)
                    } else {
                        ((t * 53.0).sin() * 0.004, (t * 41.0).cos() * 0.004)
                    };
                    let px = ox + (fly.p.0 + bx) * sw;
                    let py = oy + (fly.p.1 + by) * sw;
                    // 立體感：近大遠小、貼近鏡頭時失焦
                    let sc = depth_scale(fly.z);
                    let blur = ((fly.z - 0.8) * 6.0).max(0.0);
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
                    let _ = fs.set_property("opacity", if fly.visible() { "1" } else { "0" });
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
                    let _ = hs_style.set_property(
                        "opacity",
                        &if fly.visible() {
                            format!("{ha:.3}")
                        } else {
                            "0".to_string()
                        },
                    );
                    let _ = fly_el.set_attribute("data-landed", if landed { "1" } else { "0" });

                    // 嗡嗡聲：飛的時候才有，越快越高越大聲、離吉祥物近大聲一點，左右聲像跟著蒼蠅
                    if let Some(b) = buzz.borrow().as_ref() {
                        let hidden = doc.as_ref().is_some_and(|d| d.hidden());
                        let on = !hidden && !muted.try_get_untracked().unwrap_or(true);
                        b.set_running(on);
                        if on {
                            let flying = fly.visible() && !landed;
                            let sp = (fly.v.0.hypot(fly.v.1) / MAX_SPEED).min(1.2);
                            // 離鏡頭越近越大聲（深度），也略看離吉祥物多近
                            let near = (0.25 + 0.75 * fly.z.clamp(0.0, 1.0))
                                * (1.0 / (1.0 + (fly.p.0 - 0.5).hypot(fly.p.1 - 0.6)));
                            let level = if flying {
                                (0.35 + 0.65 * sp.min(1.0)) * (0.4 + 0.6 * near)
                            } else {
                                0.0
                            };
                            let freq = 175.0 + 55.0 * sp + rnd_in(-6.0, 6.0);
                            b.set(level, freq, (fly.p.0 - 0.5) / 0.8);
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
