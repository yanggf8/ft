//! 首頁月亮王座的蝙蝠（2026-12-03 站長：吉祥物要更生動）。
//!
//! 一隻蝙蝠從遠方的小點（透視：大小＝1／距離）沿隨機路線飛近，越接近落點越慢，漸漸停在王座上的某處；吉祥物的頭（只轉水平）
//! 與眼珠（在眼眶裡左右移）一路跟著蝙蝠，蝙蝠停好之後點頭示意。停一會兒就飛走，過一陣子再換路線飛進來。
//!
//! 一個 requestAnimationFrame 迴圈：每格先讀尺寸（上一格已繪製完，不會強制重排）、再寫——
//! 蝙蝠用 `transform`，吉祥物用 `.throne` 上的 CSS 變數 `--yaw`（度）／`--look`（-1..1）／`--nod`（層框 %），
//! 由 style.css `.throne-head`／`.throne-eyes` 套用；蝙蝠飛不見時設 `data-surprised`（O 形嘴，`.throne-mouth-o`）。座標以舞台寬為單位、原點在舞台左上，視窗縮放不會跑位。
//! 減少動態效果或睡著時不啟動（頭停在正前方）。純裝飾。
//! 聲音（`throne_flutter.rs`）：使用者第一次按下頁面後才有，飛的時候小聲嗡嗡、停下就安靜；`muted` 由王座下的開關控制。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use super::throne_flutter::Flutter;
use super::throne_stacks::{THRONE_HEAD_ORIGIN, THRONE_HEAD_TURN, THRONE_STAGE_H};

/// 蝙蝠可以停的地方：(舞台寬 x%, 舞台高 y%（由上往下，＝蝙蝠中心）, 距離 D, 倒掛)。
/// 倒掛＝吊在椅背頂框內緣下（最遠）；其餘收翅坐著：椅背兩側框、扶手頂、底座邊（最近）——不停在貓身上。
/// 對照 `scripts/sprite-stack/throne.py` 的王座外形；改造型要重看。
const PERCHES: [(f64, f64, f64, bool); 9] = [
    (50.0, 7.0, 1.08, true),
    (37.0, 7.5, 1.08, true),
    (63.0, 7.5, 1.08, true),
    (13.5, 28.0, 1.05, false),
    (87.0, 31.0, 1.05, false),
    (21.5, 51.0, 0.95, false),
    (79.0, 52.0, 0.95, false),
    (12.0, 78.0, 0.86, false),
    (88.0, 78.0, 0.86, false),
];

/// 透視（2026-12-03 站長：要從小點開始變大，不然像在地上爬）：世界座標 (X, Y, D)，D＝離鏡頭的距離，
/// 王座那個平面 D＝1（舞台座標＝世界座標）。投影：螢幕＝消失點 V＋(世界−V)／D，大小＝1／D。
/// 消失點在王座頂上方，遠處的蝙蝠是那附近的一個小點。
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
    /// 不在畫面上，等到這個時間（秒）再開箭靶
    Away(f64),
    /// 箭靶正在打開，到這個時間蝙蝠從洞裡飛出來
    Opening(f64),
    /// 飛向航點；最後一個航點是落點
    Flying,
    /// 停著：從這個時間（秒）開始、到這個時間飛走
    Landed(f64, f64),
    /// 飛走（飛回遠方縮成小點，或從邊上飛出去）
    Leaving,
}

/// 箭靶（2026-12-04 站長：蝙蝠要從洞裡飛出來→黑洞太黑、蝙蝠像從邊飛出→改三色箭靶，從靶心長出來）：螢幕位置、開始打開的時間、開始關上的時間。
/// 蝙蝠從洞心以遠方小點（D_FAR）飛出；飛回遠方離開時也在同一套透視的遠點開洞讓它飛進去。
#[derive(Clone, Copy)]
struct Portal {
    x: f64,
    y: f64,
    open_at: f64,
    close_at: Option<f64>,
}

/// 箭靶打開（靶心→紅環→藍環依序長出）與收起的秒數。
const PORTAL_OPEN: f64 = 1.0;
const PORTAL_CLOSE: f64 = 0.5;

impl Portal {
    /// 大小 0..1（打開時稍微彈一下）；關完回 None。
    fn size(&self, t: f64) -> Option<f64> {
        let k = ((t - self.open_at) / PORTAL_OPEN).clamp(0.0, 1.0);
        // easeOutBack：開到 1.08 再回 1
        let c = 1.7;
        let open = 1.0 + (c + 1.0) * (k - 1.0).powi(3) + c * (k - 1.0).powi(2);
        let open = if k <= 0.0 { 0.0 } else { open };
        match self.close_at {
            Some(c0) => {
                let q = 1.0 - ((t - c0) / PORTAL_CLOSE).clamp(0.0, 1.0);
                (q > 0.0).then_some(open * q * q)
            }
            None => Some(open),
        }
    }
}

/// 蝙蝠飛不見後吉祥物張口驚訝多久（秒）、頭往後一縮的幅度（層框 %，負＝往後）。
const SURPRISE_LEN: f64 = 1.4;
const SURPRISE_JERK: f64 = -4.0;

struct Bat {
    phase: Phase,
    /// 蝙蝠飛不見的時間與最後的螢幕位置（吉祥物盯著那裡張口驚訝）
    surprise: Option<(f64, (f64, f64))>,
    portal: Option<Portal>,
    /// 顯示用的轉角（度）：飛行傾斜、坐正、倒掛翻身之間平滑過渡（不會一格跳過去閃一下）
    pose_angle: f64,
    /// 世界位置 (X, Y, D) 與速度
    w: (f64, f64, f64),
    v: (f64, f64, f64),
    /// 航點（世界座標）
    waypoints: Vec<(f64, f64, f64)>,
    /// 落點（世界座標；影子最後收攏到這裡）
    perch: (f64, f64, f64),
    /// 上一格的螢幕位置（算朝向）
    last_screen: (f64, f64),
    /// 這次的落點是倒掛
    hang: bool,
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

impl Bat {
    fn new(now: f64) -> Self {
        Bat {
            phase: Phase::Away(now + rnd_in(1.2, 3.0)),
            portal: None,
            surprise: None,
            pose_angle: 0.0,
            w: (VANISH.0, VANISH.1, D_FAR),
            v: (0.0, 0.0, 0.0),
            waypoints: Vec::new(),
            perch: (0.5, 0.0, 1.0),
            last_screen: (VANISH.0, VANISH.1),
            hang: false,
            angle: 0.0,
            yaw: 0.0,
            look: 0.0,
            last_t: None,
        }
    }

    /// 從遠方的小點飛進來：起點在消失點附近（隨機偏一點）、距離 D_FAR。
    /// 箭靶位置：王座椅背頂左右兩側的天空（正上方是夜晚台詞泡泡，不擋），夾在活動區內。
    fn portal_point(zone: Zone) -> (f64, f64) {
        let side = if rnd() < 0.5 { -1.0 } else { 1.0 };
        (
            (0.5 + side * rnd_in(0.42, 0.62)).clamp(zone.l + 0.14, zone.r - 0.14),
            rnd_in(0.04, 0.2).max(zone.t + 0.09),
        )
    }

    /// 從箭靶的洞心飛出：起點＝洞的位置、距離 D_FAR（小點）。
    fn start_flight(&mut self, zone: Zone, (sx, sy): (f64, f64)) {
        self.w = unproject(sx, sy, D_FAR);
        self.v = (0.0, 0.0, -MAX_SPEED * D_FAR * 0.5);
        self.last_screen = self.screen();
        let (px, py, pd, hang) = PERCHES[(rnd() * PERCHES.len() as f64) as usize % PERCHES.len()];
        self.hang = hang;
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
        self.phase = Phase::Flying;
    }

    /// 飛走：一半飛回遠方縮成小點，一半從邊上飛出去。
    fn start_leaving(&mut self, t: f64, zone: Zone) {
        let last = if rnd() < 0.5 {
            // 飛回遠方：先在遠點開好箭靶（飛到那裡約 3 秒，提早 1 秒開），蝙蝠縮成小點鑽進洞裡
            let (px, py) = Self::portal_point(zone);
            self.portal = Some(Portal {
                x: px,
                y: py,
                open_at: t + 1.0,
                close_at: None,
            });
            unproject(px, py, D_FAR + 2.0)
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
                    let (px, py) = Self::portal_point(zone);
                    self.portal = Some(Portal {
                        x: px,
                        y: py,
                        open_at: t,
                        close_at: None,
                    });
                    self.phase = Phase::Opening(t + PORTAL_OPEN);
                }
                0.0
            }
            Phase::Opening(until) => {
                if t >= until {
                    let at = self.portal.map_or((VANISH.0, VANISH.1), |p| (p.x, p.y));
                    self.start_flight(zone, at);
                }
                0.0
            }
            Phase::Landed(since, until) => {
                if t >= until {
                    self.start_leaving(t, zone);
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
                self.fly_step(t, dt, zone);
                0.0
            }
        }
    }

    fn fly_step(&mut self, t: f64, dt: f64, zone: Zone) {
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
        // 正面看的蝙蝠不轉向，往哪邊飛就往哪邊傾斜（壓翅轉彎）
        if dt > 0.0 {
            let bank = (sdx / dt * 28.0).clamp(-28.0, 28.0);
            self.angle += (bank - self.angle) * (1.0 - (-dt * 7.0).exp());
        }
        let _ = sdy;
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
            self.surprise = Some((t, s));
        }
        // 箭靶：飛出來、離洞夠遠就關上；鑽回洞裡（Away）之後也關上
        if let Some(p) = self.portal.as_mut() {
            let gone = matches!(self.phase, Phase::Away(_));
            let out = self.phase == Phase::Flying && self.w.2 < 4.0;
            if p.close_at.is_none() && (gone || out) {
                p.close_at = Some(t);
            }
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
        !matches!(self.phase, Phase::Away(_) | Phase::Opening(_))
    }

    /// 箭靶此刻的 (x, y, 大小)；關完就清掉。
    fn portal_now(&mut self, t: f64) -> Option<(f64, f64, f64)> {
        let p = self.portal?;
        match p.size(t) {
            Some(sz) => Some((p.x, p.y, sz)),
            None => {
                self.portal = None;
                None
            }
        }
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

/// 蝙蝠本身（像素風 SVG：身體、紅眼、兩片會拍的翅膀）。`zone_ref` 是活動區（CSS `.throne-batzone`，
/// 舞台的子元素，已 overflow 裁切）、`stage_ref` 是 `.throne`（寫入 `--yaw`／`--look`／`--nod`）。
#[component]
pub fn ThroneBat(
    stage_ref: NodeRef<leptos::html::Div>,
    zone_ref: NodeRef<leptos::html::Div>,
    /// 蝙蝠聲靜音（王座下的開關）
    muted: RwSignal<bool>,
) -> impl IntoView {
    let bat_ref = NodeRef::<leptos::html::Div>::new();
    let shadow_ref = NodeRef::<leptos::html::Div>::new();
    let portal_ref = NodeRef::<leptos::html::Div>::new();
    // on_cleanup 要求 Send：用原子旗標（wasm 單執行緒，等同 Cell）。卸載後由下一格 rAF 收拾
    // （拿掉事件監聽、關掉 AudioContext）——所以卸載時不取消 rAF。
    let alive = Arc::new(AtomicBool::new(true));

    Effect::new({
        let alive = alive.clone();
        move |_| {
            let (Some(stage), Some(zone_el), Some(bat_el), Some(shadow_el), Some(portal_el)) = (
                stage_ref.get(),
                zone_ref.get(),
                bat_ref.get(),
                shadow_ref.get(),
                portal_ref.get(),
            ) else {
                return;
            };
            if reduced_motion() {
                return;
            }
            let Some(win) = web_sys::window() else {
                return;
            };
            let state = Rc::new(RefCell::new(None::<Bat>));
            // 聲音：第一次按下（滑鼠／觸控／鍵盤）才建立 AudioContext（自動播放政策）
            let flutter: Rc<RefCell<Option<Flutter>>> = Rc::new(RefCell::new(None));
            let on_gesture: Closure<dyn FnMut()> = Closure::new({
                let flutter = flutter.clone();
                move || {
                    let mut b = flutter.borrow_mut();
                    if b.is_none() {
                        *b = Flutter::new();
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
            let mut was_landed = false;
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
                    if let Some(b) = flutter.borrow_mut().take() {
                        b.close();
                    }
                    tick2.borrow_mut().take();
                    return;
                }
                let t = ms / 1000.0;
                let mut st = state.borrow_mut();
                let bat = st.get_or_insert_with(|| Bat::new(t));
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
                    let dt = bat.last_t.map_or(0.0, |lt| (t - lt).clamp(0.0, 0.05));
                    bat.last_t = Some(t);
                    let nod = bat.step(t, dt, zone);

                    // 頭（只轉水平）與眼珠跟著蝙蝠；蝙蝠不在時慢慢回正
                    let head_x = THRONE_HEAD_ORIGIN.0 as f64 / 100.0;
                    let (fsx, fsy) = bat.screen();
                    // 遠處的小點還不太注意，飛近了才轉頭盯著
                    let attention = ((5.0 - bat.w.2) / 3.0).clamp(0.0, 1.0);
                    // 蝙蝠剛飛不見：盯著消失的地方、張口驚訝、頭往後一縮
                    let surprised = bat.surprise.filter(|(s0, _)| t - s0 < SURPRISE_LEN);
                    let (yaw_to, look_to, rate) = if let Some((_, (gx, _))) = surprised {
                        let dx = gx - head_x;
                        (
                            -(dx / 0.6).clamp(-1.0, 1.0) * THRONE_HEAD_TURN as f64,
                            (dx / 0.3).clamp(-1.0, 1.0),
                            1.0,
                        )
                    } else if bat.visible() && attention > 0.0 {
                        let dx = fsx - head_x;
                        (
                            -(dx / 0.6).clamp(-1.0, 1.0) * THRONE_HEAD_TURN as f64 * attention,
                            (dx / 0.3).clamp(-1.0, 1.0) * attention,
                            1.0,
                        )
                    } else {
                        (0.0, 0.0, 0.35)
                    };
                    bat.yaw += (yaw_to - bat.yaw) * (1.0 - (-dt * 3.5 * rate).exp());
                    bat.look += (look_to - bat.look) * (1.0 - (-dt * 10.0 * rate).exp());

                    // 再寫
                    let s = web_sys::HtmlElement::style(&stage);
                    let _ = s.set_property("--yaw", &format!("{:.2}", bat.yaw));
                    let _ = s.set_property("--look", &format!("{:.3}", bat.look));
                    let nod = match surprised {
                        Some((s0, _)) => {
                            let k = ((t - s0) / 0.45).clamp(0.0, 1.0);
                            nod + SURPRISE_JERK * (k * std::f64::consts::PI).sin()
                        }
                        None => nod,
                    };
                    let _ = s.set_property("--nod", &format!("{nod:.2}"));
                    let _ = stage.set_attribute(
                        "data-surprised",
                        if surprised.is_some() { "1" } else { "0" },
                    );
                    let landed = matches!(bat.phase, Phase::Landed(..));
                    // 倒掛時整隻翻過來、微微晃；坐著擺正
                    let target = match (landed, bat.hang) {
                        (true, true) => 180.0 + (t * 1.7).sin() * 4.0,
                        (true, false) => 0.0,
                        _ => bat.angle,
                    };
                    bat.pose_angle += (target - bat.pose_angle) * (1.0 - (-dt * 9.0).exp());
                    let angle = bat.pose_angle;
                    // 飛行時：懸停般上下浮動＋高頻抖動（嗡嗡感），幅度隨距離縮小；停著不動
                    let d = bat.w.2;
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
                    let fs = web_sys::HtmlElement::style(&bat_el);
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
                    let _ = fs.set_property("opacity", &format!("{:.3}", bat.alpha()));
                    // 箭靶：位置寫 transform，開合寫 --k（CSS 由靶心往外一圈圈長出來、關時由外往內收）
                    let ps = web_sys::HtmlElement::style(&portal_el);
                    match bat.portal_now(t) {
                        Some((qx, qy, qs)) => {
                            let _ = ps.set_property(
                                "transform",
                                &format!("translate({:.1}px,{:.1}px)", ox + qx * sw, oy + qy * sw),
                            );
                            let _ = ps.set_property("--k", &format!("{qs:.3}"));
                            let _ = ps.set_property("opacity", "1");
                        }
                        None => {
                            let _ = ps.set_property("opacity", "0");
                        }
                    }
                    // 地面影子
                    let (hx, hy, ha, hs) = bat.shadow();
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
                    let _ = bat_el.set_attribute("data-landed", if landed { "1" } else { "0" });
                    // 剛停好：吱吱兩聲
                    let just_landed = landed && !was_landed;
                    was_landed = landed;

                    // 振翅聲：飛的時候才有，飛得快、離鏡頭近（1／D）大聲；左右聲像跟著蝙蝠；剛停好吱吱兩聲
                    if let Some(b) = flutter.borrow().as_ref() {
                        let hidden = doc.as_ref().is_some_and(|d| d.hidden());
                        let on = !hidden && !muted.try_get_untracked().unwrap_or(true);
                        b.set_running(on);
                        if on {
                            let flying = bat.visible() && !landed;
                            let sp = (bat.v.0.hypot(bat.v.1).hypot(bat.v.2)
                                / (MAX_SPEED * d.max(0.6)))
                            .min(1.2);
                            // 聲音大小跟距離走（1／D）：遠處的小點幾乎聽不到，衝到鏡頭前最大聲
                            let near = (0.8 / d).min(1.0);
                            let level = if flying {
                                (0.35 + 0.65 * sp.min(1.0)) * (0.4 + 0.6 * near)
                            } else {
                                0.0
                            };
                            let pan = (fsx - 0.5) / 0.8;
                            b.set(level, pan);
                            if just_landed {
                                b.chirp(0.5 + 0.5 * near);
                            }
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
      // 三色箭靶（外藍、中紅、靶心金，白線分隔）：從靶心長出來，蝙蝠從靶心以遠方小點飛出
      <div class="throne-target" node_ref=portal_ref>
        <div class="throne-target-ring throne-target-blue"></div>
        <div class="throne-target-ring throne-target-red"></div>
        <div class="throne-target-ring throne-target-gold"></div>
      </div>
      <div class="throne-bat-shadow" node_ref=shadow_ref></div>
      <div class="throne-bat" node_ref=bat_ref data-landed="0">
        // 正面看的蝙蝠：兩片膜翼（指骨＋扇形下緣）各包在自己的拍翅框裡繞肩膀上下拍；右翼＝左翼鏡像
        <svg viewBox="0 0 40 26">
          <g class="throne-bat-side">
            <g class="throne-bat-wing">
              <path class="throne-bat-membrane"
                d="M17 11 L11 5 L1.5 6.5 Q3.5 9.5 2.8 13 Q5.2 11.2 7.2 13.6 Q9.2 11.6 11.2 14.4 Q13.6 12.6 17.5 16 Z" />
              <path class="throne-bat-bone" d="M17 11 L11 5 L1.5 6.5 M11 5 L2.8 13 M11 5 L7.2 13.6 M11 5 L11.2 14.4" />
            </g>
          </g>
          <g class="throne-bat-side" transform="translate(40 0) scale(-1 1)">
            <g class="throne-bat-wing">
              <path class="throne-bat-membrane"
                d="M17 11 L11 5 L1.5 6.5 Q3.5 9.5 2.8 13 Q5.2 11.2 7.2 13.6 Q9.2 11.6 11.2 14.4 Q13.6 12.6 17.5 16 Z" />
              <path class="throne-bat-bone" d="M17 11 L11 5 L1.5 6.5 M11 5 L2.8 13 M11 5 L7.2 13.6 M11 5 L11.2 14.4" />
            </g>
          </g>
          <ellipse class="throne-bat-body" cx="20" cy="15" rx="3.8" ry="5.4" />
          <ellipse class="throne-bat-belly" cx="20" cy="16" rx="2.2" ry="3.4" />
          <path class="throne-bat-body" d="M16.6 8.6 L16.8 3.2 L19 7 Z M23.4 8.6 L23.2 3.2 L21 7 Z" />
          <circle class="throne-bat-body" cx="20" cy="9.2" r="3.6" />
          <circle class="throne-bat-eye" cx="18.6" cy="9" r="0.9" />
          <circle class="throne-bat-eye" cx="21.4" cy="9" r="0.9" />
          <path class="throne-bat-feet" d="M18.6 20.2 L18.2 21.6 M21.4 20.2 L21.8 21.6" />
        </svg>
      </div>
    }
}
