//! 首頁月亮王座的蒼蠅（2026-12-03 站長：吉祥物要更生動）。
//!
//! 一隻蒼蠅從隨機的邊、沿隨機路線飛進來，越接近落點越慢，漸漸停在王座上的某處；吉祥物的頭（只轉水平）
//! 與眼珠（在眼眶裡左右移）一路跟著蒼蠅，蒼蠅停好之後點頭示意。停一會兒就飛走，過一陣子再換路線飛進來。
//!
//! 一個 requestAnimationFrame 迴圈：每格先讀尺寸（上一格已繪製完，不會強制重排）、再寫——
//! 蒼蠅用 `transform`，吉祥物用 `.throne` 上的 CSS 變數 `--yaw`（度）／`--look`（-1..1）／`--nod`（層框 %），
//! 由 style.css `.throne-head`／`.stack-cell-c` 套用。座標以舞台寬為單位、原點在舞台左上，視窗縮放不會跑位。
//! 減少動態效果或睡著時不啟動（頭停在正前方）。純裝飾、無聲音。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use super::throne_stacks::{THRONE_HEAD_ORIGIN, THRONE_HEAD_TURN, THRONE_STAGE_H};

/// 蒼蠅可以停的地方（舞台寬 x%、舞台高 y%，由上往下）：椅背頂框、椅背兩側框、扶手頂、底座邊——
/// 都是王座的石面或底座，不停在貓身上。對照 `scripts/sprite-stack/throne.py` 的王座外形；改王座造型要重看。
const PERCHES: [(f64, f64); 9] = [
    (50.0, 3.0),
    (34.0, 5.5),
    (66.0, 5.5),
    (13.5, 30.0),
    (87.0, 33.0),
    (21.5, 53.0),
    (79.0, 54.0),
    (12.0, 80.0),
    (88.0, 80.0),
];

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
    /// 位置與速度（舞台寬單位；y 往下）
    p: (f64, f64),
    v: (f64, f64),
    waypoints: Vec<(f64, f64)>,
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
    fn edge_point(self) -> (f64, f64) {
        let m = 0.08;
        match (rnd() * 3.0) as u32 {
            0 => (self.l - m, rnd_in(self.t, self.b * 0.7)),
            1 => (self.r + m, rnd_in(self.t, self.b * 0.7)),
            _ => (rnd_in(self.l, self.r), self.t - m),
        }
    }

    fn inner_point(self) -> (f64, f64) {
        (
            rnd_in(self.l + 0.05, self.r - 0.05),
            rnd_in(self.t + 0.05, self.b * 0.75),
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
            waypoints: Vec::new(),
            rest_angle: 0.0,
            angle: 0.0,
            yaw: 0.0,
            look: 0.0,
            last_t: None,
        }
    }

    fn start_flight(&mut self, zone: Zone) {
        self.p = zone.edge_point();
        let (dx, dy) = (rnd_in(-0.3, 0.3), rnd_in(-0.1, 0.3));
        self.v = (
            (0.5 - self.p.0).signum() * 0.5 + dx,
            (0.3 - self.p.1).signum() * 0.2 + dy,
        );
        let (px, py) = PERCHES[(rnd() * PERCHES.len() as f64) as usize % PERCHES.len()];
        let perch = (
            px / 100.0 + rnd_in(-0.015, 0.015),
            py / 100.0 * THRONE_STAGE_H as f64,
        );
        let n = 2 + (rnd() * 3.0) as usize;
        self.waypoints = (0..n).map(|_| zone.inner_point()).collect();
        self.waypoints.push(perch);
        self.rest_angle = rnd_in(-50.0, 50.0);
        self.phase = Phase::Flying;
    }

    fn start_leaving(&mut self, zone: Zone) {
        self.waypoints = vec![zone.inner_point(), zone.edge_point()];
        self.v = (rnd_in(-0.3, 0.3), -0.4);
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
        let (dx, dy) = (wp.0 - self.p.0, wp.1 - self.p.1);
        let dist = dx.hypot(dy).max(1e-6);
        // 越接近落點越慢（漸漸停下）；途中的航點全速、帶亂飛
        let speed = if landing {
            MAX_SPEED * (dist / 0.35).min(1.0)
        } else {
            MAX_SPEED
        };
        let want = (dx / dist * speed, dy / dist * speed);
        let jitter = if landing {
            (dist / 0.35).min(1.0) * 2.5
        } else {
            5.0
        };
        self.v.0 += ((want.0 - self.v.0) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.v.1 += ((want.1 - self.v.1) * STEER + rnd_in(-jitter, jitter)) * dt;
        self.p.0 += self.v.0 * dt;
        self.p.1 += self.v.1 * dt;
        let sp = self.v.0.hypot(self.v.1);
        if sp > 0.02 {
            self.angle = self.v.1.atan2(self.v.0).to_degrees() + 90.0;
        }
        if landing {
            if dist < 0.006 && sp < 0.05 {
                self.p = wp;
                self.v = (0.0, 0.0);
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

    fn visible(&self) -> bool {
        !matches!(self.phase, Phase::Away(_))
    }
}

fn reduced_motion() -> bool {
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
) -> impl IntoView {
    let fly_ref = NodeRef::<leptos::html::Div>::new();
    // on_cleanup 要求 Send：用原子型別（wasm 單執行緒，等同 Cell）
    let alive = Arc::new(AtomicBool::new(true));
    let raf_id = Arc::new(AtomicI32::new(0));

    Effect::new({
        let alive = alive.clone();
        let raf_id = raf_id.clone();
        move |_| {
            let (Some(stage), Some(zone_el), Some(fly_el)) =
                (stage_ref.get(), zone_ref.get(), fly_ref.get())
            else {
                return;
            };
            if reduced_motion() {
                return;
            }
            let Some(win) = web_sys::window() else {
                return;
            };
            let state = Rc::new(RefCell::new(None::<Fly>));
            let tick: TickSlot = Rc::new(RefCell::new(None));
            let tick2 = tick.clone();
            let alive = alive.clone();
            let raf_id2 = raf_id.clone();
            let win2 = win.clone();
            *tick.borrow_mut() = Some(Closure::new(move |ms: f64| {
                if !alive.load(Ordering::Relaxed) {
                    // 元件已卸載：斷開閉包自我引用，讓它被回收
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
                    let fs = web_sys::HtmlElement::style(&fly_el);
                    let _ = fs.set_property(
                        "transform",
                        &format!("translate({px:.1}px,{py:.1}px) rotate({angle:.1}deg)"),
                    );
                    let _ = fs.set_property("opacity", if fly.visible() { "1" } else { "0" });
                    let _ = fly_el.set_attribute("data-landed", if landed { "1" } else { "0" });
                }
                drop(st);
                if let Some(cb) = tick2.borrow().as_ref() {
                    if let Ok(id) = win2.request_animation_frame(cb.as_ref().unchecked_ref()) {
                        raf_id2.store(id, Ordering::Relaxed);
                    }
                }
            }));
            let first = tick.borrow().as_ref().and_then(|cb| {
                win.request_animation_frame(cb.as_ref().unchecked_ref())
                    .ok()
            });
            if let Some(id) = first {
                raf_id.store(id, Ordering::Relaxed);
            }
        }
    });

    on_cleanup(move || {
        alive.store(false, Ordering::Relaxed);
        if let Some(w) = web_sys::window() {
            let _ = w.cancel_animation_frame(raf_id.load(Ordering::Relaxed));
        }
    });

    view! {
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
