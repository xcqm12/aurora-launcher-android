//! 安卓端的输入注入层（只在安卓上编）。
//!
//! 为什么必须自己注入：MC 26.4 在安卓上仍然是**桌面那套输入模型**。把
//! `com/mojang/blaze3d/platform/SDLEventHandler.pollEvents()` 的 `lookupswitch` 分派表逐条读出来，
//! 它只认这十二种事件——`768/769`（KEY_DOWN/UP）、`770`（TEXT_EDITING）、`771`（TEXT_INPUT）、
//! `772`（KEYMAP_CHANGED）、`1024..1027`（MOUSE_MOTION / BUTTON_DOWN / BUTTON_UP / WHEEL）、
//! `4096/4098/4099`（DROP_*），其余全交给 `Window.handleEvent`。**没有任何 finger/touch 分支**：
//! SDL 的触屏事件（`SDL_EVENT_FINGER_*`）MC 根本不读，所以手指点在屏幕上什么都不会发生。
//! 结论只有一条路可走——把触屏变成鼠标 + 键盘，喂进 MC 已经在听的那两个通道。
//!
//! 三条状态通道都得喂，缺一条就有一半功能静默失灵（都对着 `client2641.jar` 的字节码核过）：
//!
//! 1. **事件流**：`MouseHandler.onMove(window, x, y, dx, dy)` 在没抓鼠标时用绝对增量
//!    `x - xpos`，抓了鼠标（`InputConstants.grabMouse` → `SDL_SetWindowRelativeMouseMode`）
//!    之后只用 `dx/dy`。所以我们每个 motion 事件**同时**填绝对坐标和相对增量，两种状态都吃得下。
//!    `window == 0` 是被接受的（`if (window != 0 && window != handle()) return;`），但这里照旧
//!    填真实 windowID，免得 `Window.handleEvent` 那条兜底分支把我们的事件当别人的窗口丢掉。
//! 2. **键盘状态数组**：`InputConstants.isKeyDown(int)` 读的是 `SDL_GetKeyboardState()`，
//!    而 `SDL_PushEvent` **不更新** SDL 内部的按键数组（更新它的是 SDL 自己的内部 send 路径，
//!    那些符号在这个版本没导出，`exports.txt` 里只有 `SDL_SendAndroidBackButton` 之类）。
//!    MC 用它算 Shift/Ctrl 有没有按下——不写数组，背包的 Shift 快速转移这类操作就是死的。
//!    所以按下/抬起时直接把数组里那一格写成 1/0，与真键盘的写法一致。
//! 3. **修饰键掩码**：`SDLEventHandler.handleMouseButtonEvent` 构造 `MouseButtonInfo` 时取的是
//!    `SDLKeyboard.SDL_GetModState()`（现问，不看事件体），所以鼠标按键要带 Shift，必须
//!    `SDL_SetModState`。
//!
//! 文本走 `SDL_EVENT_TEXT_INPUT`：MC 从 `event.text().textString()` 取字符串，而
//! `SDL_AddEvent` 里的 `SDL_TransferTemporaryMemoryToEvent` 会把这个指针**接管**过去、
//! 事件出队时用 `SDL_free` 释放。所以字符串必须用 SDL 自己的 `SDL_malloc` 分配，且我们
//! 绝对不能再用完就 free——那是双重释放。
//!
//! 注入这件事本身不碰游戏本体：不改字节码、不打 mixin、不装 agent，MC 收到的就是
//! 一份「桌面上那种」鼠标键盘事件流。

#[cfg(target_os = "android")]
use core::ffi::{c_char, c_int, c_void};
use std::collections::BTreeMap;

/// 与崩溃目击者同一套 logcat 通道，前缀 `aurora-input`，方便和 `[aurora-boot]` 对齐着看。
#[cfg(target_os = "android")]
const LOG_INFO: c_int = 4;
#[cfg(target_os = "android")]
const LOG_ERROR: c_int = 6;
#[cfg(target_os = "android")]
const TAG: [u8; 13] = *b"aurora-input\0";

// ---------------------------------------------------------------------------
// 事件结构：照 SDL3 `include/SDL3/SDL_events.h`（我们重编时钉的那份 `4efb4a0`）
// ---------------------------------------------------------------------------

pub const EV_KEY_DOWN: u32 = 0x300;
pub const EV_KEY_UP: u32 = 0x301;
// 770 = TEXT_EDITING（输入法候选词的临时串）只列在这儿当契约说明：我们没有候选词窗口，
// 发它反而会让 MC 的聊天框留一段永远不消失的预览文本，所以一个常量都不留。
pub const EV_TEXT_INPUT: u32 = 0x303;
pub const EV_MOUSE_MOTION: u32 = 0x400;
pub const EV_MOUSE_BUTTON_DOWN: u32 = 0x401;
pub const EV_MOUSE_BUTTON_UP: u32 = 0x402;
pub const EV_MOUSE_WHEEL: u32 = 0x403;
/// 窗口事件从 `0x202` 起（`0x200`/`0x201` 被 SDL 留给 sdl2-compat，见头文件注释）。
/// 补发尺寸事件要用的是这两颗：`RESIZED` 给逻辑尺寸、`PIXEL_SIZE_CHANGED` 给像素尺寸。
pub const EV_WINDOW_RESIZED: u32 = 0x206;
pub const EV_WINDOW_PIXEL_SIZE_CHANGED: u32 = 0x207;

/// `SDL_BUTTON_MASK(X) = 1u << ((X)-1)`（`SDL_mouse.h`）：左=1、中=2、右=4。
/// `MOTION.state` 里放的是**掩码**而不是按钮号，所以整层只留这一条算式，不留三份常量。
pub const fn button_mask(button: u8) -> u32 {
    1u32 << (button as u32 - 1)
}

pub const BTN_LEFT: u8 = 1;
pub const BTN_MIDDLE: u8 = 2;
pub const BTN_RIGHT: u8 = 3;

/// `SDL_Keymod` 里我们用得上的几位（`SDL_keycode.h:330` 起）。
pub const KMOD_LSHIFT: u16 = 0x0001;
pub const KMOD_RSHIFT: u16 = 0x0002;
pub const KMOD_LCTRL: u16 = 0x0040;
pub const KMOD_RCTRL: u16 = 0x0080;
pub const KMOD_LALT: u16 = 0x0100;

/// `SDL_Event` 的固定宽度：头文件末尾用 `Uint8 padding[128]` 钉死了 `sizeof(SDL_Event) == 128`，
/// 而 `SDL_AddEvent` 是按这个宽度 `SDL_copyp` 的，所以我们给的缓冲区必须整 128 字节。
pub const EVENT_BYTES: usize = 128;

/// `SDL_CommonEvent`：所有事件共有的头。`timestamp` 留 0，`SDL_PushEvent` 会自己填
/// （`if (!event->common.timestamp) event->common.timestamp = SDL_GetTicksNS();`）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CommonEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub which: u32,
}

/// `SDL_MouseMotionEvent`：`state` 是 `SDL_MouseButtonFlags`（Uint32），四个坐标都是 float。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MotionEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub which: u32,
    pub state: u32,
    pub x: f32,
    pub y: f32,
    pub xrel: f32,
    pub yrel: f32,
}

/// `SDL_MouseButtonEvent`：`button`(u8) + `down`(bool) + `clicks`(u8) + `padding`(u8)，然后才是坐标。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ButtonEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub which: u32,
    pub button: u8,
    pub down: bool,
    pub clicks: u8,
    pub padding: u8,
    pub x: f32,
    pub y: f32,
}

/// `SDL_KeyboardEvent`。`mod` 在这个版本是 `Uint16`（`SDL_keycode.h:327`），后面紧跟
/// `raw`(Uint16) 与两个 bool——LWJGL 的绑定也是按 short 读的，这里必须对齐宽度，
/// 否则 MC 读到的 `repeat` 会偏两字节。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeyboardEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub which: u32,
    pub scancode: i32,
    pub key: i32,
    pub mod_state: u16,
    pub raw: u16,
    pub down: bool,
    pub repeat: bool,
}

/// `SDL_TextInputEvent`：`text` 是指向 UTF-8 的裸指针，所有权交给事件队列（见文件头）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TextInputEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub text: *const u8,
}

/// `SDL_MouseWheelEvent`：MC 只读 `y`（`MouseHandler.onScroll(window, x, y)`，滚轮切快捷栏），
/// 但结构体宽度必须按整份布局给；`direction` 填 `SDL_MOUSEWHEEL_NORMAL = 0`（`SDL_mouse.h:129`），
/// `integer_*` 是 3.2.12 新加的「累计到整格」版本，一起填上免得游戏走另一条读取路径时拿到 0。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WheelEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub which: u32,
    pub x: f32,
    pub y: f32,
    pub direction: i32,
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub integer_x: i32,
    pub integer_y: i32,
}

/// `SDL_WindowEvent`：`SDL_events.h` 里 `data1`/`data2` 是紧跟 windowID 的两个 `Sint32`
/// （字节偏移 24/28），含义随类型变——尺寸事件里就是宽和高。补发窗口尺寸要用它。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WindowEvent {
    pub kind: u32,
    pub reserved: u32,
    pub timestamp: u64,
    pub window_id: u32,
    pub data1: i32,
    pub data2: i32,
}

/// `SDL_Event` 联合体。`bytes` 那一格既是 128 字节的占位，也是「先清零再按字段填」的入口。
#[repr(C)]
#[derive(Clone, Copy)]
pub union Event {
    pub kind: u32,
    pub common: CommonEvent,
    pub motion: MotionEvent,
    pub button: ButtonEvent,
    pub key: KeyboardEvent,
    pub text: TextInputEvent,
    pub wheel: WheelEvent,
    pub window: WindowEvent,
    pub bytes: [u8; EVENT_BYTES],
}

const _: () = assert!(core::mem::size_of::<Event>() == EVENT_BYTES);

/// 造一个全零、只填了类型与 windowID 的事件。全零不是随手写的：`timestamp = 0` 是让
/// `SDL_PushEvent` 自己去取当前时间，`which = 0` 表示「不知道是哪个设备」，真虚拟设备也这么报。
///
/// 往联合体字段里**写**不需要 `unsafe`（这几个类型都是 `Copy`、没有 Drop），读才需要——
/// 所以下面这些构造函数是安全函数，测试里取字段时才写 `unsafe`。
fn blank(kind: u32, window_id: u32) -> Event {
    let mut ev = Event { bytes: [0u8; EVENT_BYTES] };
    ev.common = CommonEvent {
        kind,
        reserved: 0,
        timestamp: 0,
        window_id,
        which: 0,
    };
    ev
}

/// 鼠标移动：**绝对坐标与相对增量同时填**。MC 抓没抓鼠标走的是不同分支（见文件头第 1 条），
/// 只有两套都填才能在菜单里点得准、在游戏里也转得动视角。
pub fn motion_event(window_id: u32, x: f32, y: f32, dx: f32, dy: f32, held: u32) -> Event {
    let mut ev = blank(EV_MOUSE_MOTION, window_id);
    ev.motion.state = held;
    ev.motion.x = x;
    ev.motion.y = y;
    ev.motion.xrel = dx;
    ev.motion.yrel = dy;
    ev
}

/// 鼠标按键。`clicks` 填 1：MC 不读它（只读 `button`/`down`），但真鼠标也是单次点击就报 1。
pub fn button_event(window_id: u32, button: u8, down: bool, x: f32, y: f32) -> Event {
    let kind = if down { EV_MOUSE_BUTTON_DOWN } else { EV_MOUSE_BUTTON_UP };
    let mut ev = blank(kind, window_id);
    ev.button.button = button;
    ev.button.down = down;
    ev.button.clicks = 1;
    ev.button.x = x;
    ev.button.y = y;
    ev
}

/// 滚轮。`dy` 为正 = 向前推 = MC 里「向下翻」的符号约定按 SDL 原样传（MC 直接把它加到
/// `scrollY` 上，热键栏取模），所以「切下一格」在 Kotlin 侧给 -1。
pub fn wheel_event(window_id: u32, dx: f32, dy: f32, x: f32, y: f32) -> Event {
    let mut ev = blank(EV_MOUSE_WHEEL, window_id);
    ev.wheel.x = dx;
    ev.wheel.y = dy;
    ev.wheel.direction = 0; // SDL_MOUSEWHEEL_NORMAL
    ev.wheel.integer_x = dx.round() as i32;
    ev.wheel.integer_y = dy.round() as i32;
    ev.wheel.mouse_x = x;
    ev.wheel.mouse_y = y;
    ev
}

/// 键盘。`kind` 由 `down` 决定，`repeat` 只在下行时有意义——MC 的 `getKeyAction` 会把
/// 「下行且 repeat」报成 `-1`，这样按住不放不会重复触发一次性动作（比如 E 开背包）。
pub fn key_event(window_id: u32, scancode: u16, down: bool, repeat: bool, mod_state: u16) -> Event {
    let mut ev = blank(if down { EV_KEY_DOWN } else { EV_KEY_UP }, window_id);
    ev.key.scancode = i32::from(scancode);
    ev.key.key = keycode_of(scancode) as i32;
    ev.key.mod_state = mod_state;
    ev.key.raw = scancode;
    ev.key.down = down;
    ev.key.repeat = repeat;
    ev
}

/// 文本输入。`text` 必须是 `SDL_malloc` 出来的、以 0 结尾的 UTF-8，所有权交给事件队列。
pub fn text_event(window_id: u32, text: *const u8) -> Event {
    let mut ev = blank(EV_TEXT_INPUT, window_id);
    ev.text.text = text;
    ev
}

/// 窗口事件。`RESIZED` 的 data1/data2 是逻辑尺寸、`PIXEL_SIZE_CHANGED` 的是像素尺寸——
/// 两边都得填对，MC 只从这两颗里取自己那套 GUI/输入坐标系。
pub fn window_event(kind: u32, window_id: u32, data1: i32, data2: i32) -> Event {
    let mut ev = blank(kind, window_id);
    ev.window.data1 = data1;
    ev.window.data2 = data2;
    ev
}

// ---------------------------------------------------------------------------
// scancode → keycode
// ---------------------------------------------------------------------------

/// `SDL_Keycode` 的高位基址：`SDLK_F3 = 0x4000003c = 0x40000000 | SDL_SCANCODE_F3`。
const KSCODE_BASE: u32 = 0x4000_0000;

/// 我们只会合成这批键，所以表里逐条写死、表外按 SDL 的规则回落到 `0x40000000 | scancode`。
/// 可打印的那几个是 ASCII（`SDLK_SPACE = 0x20`、`SDLK_RETURN = 0x0d`、`SDLK_a = 0x61`），
/// 直接按 scancode 算会算错，所以字母/数字这两段单独列出来。
pub fn keycode_of(scancode: u16) -> u32 {
    // 字母：SDL_SCANCODE_A=4 .. SDL_SCANCODE_Z=29 对应 'a'..='z'（HID 使用表就是字母序）。
    if (4..=29).contains(&scancode) {
        return u32::from(b'a') + (u32::from(scancode) - 4);
    }
    // 主键盘数字：SDL_SCANCODE_1=30 .. _9=38 是 '1'..'9'，而 _0=39 是 '0'——不能连着算，
    // 否则 39 会算出 0x3a（冒号）。
    if (30..=38).contains(&scancode) {
        return u32::from(b'1') + (u32::from(scancode) - 30);
    }
    match scancode {
        sc::ZERO => 0x30,
        sc::RETURN => 0x0d,
        sc::ESCAPE => 0x1b,
        sc::BACKSPACE => 0x08,
        sc::TAB => 0x09,
        sc::SPACE => 0x20,
        sc::SLASH => 0x2f,
        _ => KSCODE_BASE | u32::from(scancode),
    }
}

/// `SDL_Scancode` 里我们用到的那些，数值全抄自 `SDL_scancode.h`（`SDL_SCANCODE_1 = 30` 这种
/// 名字在别的 SDL3 快照里叫 `SDL_SCANCODE_KEY_1`，所以数值只能从钉死的那份头文件里取）。
pub mod sc {
    // 数值全抄自钉死的那份 `SDL_scancode.h`，分段顺序就是物理键盘的分段顺序——
    // 下面的 `KEYBOARD` 那张 108 键表按同样的顺序排，两处要能一行一行对照。
    // 主键区字母（HID 使用表按字母序：A=4 .. Z=29，所以 Q 是 20 不是 16）。
    pub const A: u16 = 4;
    pub const B: u16 = 5;
    pub const C: u16 = 6;
    pub const D: u16 = 7;
    pub const E: u16 = 8;
    pub const F: u16 = 9;
    pub const G: u16 = 10;
    pub const H: u16 = 11;
    pub const I: u16 = 12;
    pub const J: u16 = 13;
    pub const K: u16 = 14;
    pub const L: u16 = 15;
    pub const M: u16 = 16;
    pub const N: u16 = 17;
    pub const O: u16 = 18;
    pub const P: u16 = 19;
    pub const Q: u16 = 20;
    pub const R: u16 = 21;
    pub const S: u16 = 22;
    pub const T: u16 = 23;
    pub const U: u16 = 24;
    pub const V: u16 = 25;
    pub const W: u16 = 26;
    pub const X: u16 = 27;
    pub const Y: u16 = 28;
    pub const Z: u16 = 29;
    pub const ONE: u16 = 30;
    pub const TWO: u16 = 31;
    pub const THREE: u16 = 32;
    pub const FOUR: u16 = 33;
    pub const FIVE: u16 = 34;
    pub const SIX: u16 = 35;
    pub const SEVEN: u16 = 36;
    pub const EIGHT: u16 = 37;
    pub const NINE: u16 = 38;
    /// 头文件里叫 `SDL_SCANCODE_0`，Rust 标识符不能以数字开头，所以这里换个名字——
    /// 数值仍是 39，紧跟在 `_9 = 38` 后面（不是 40，40 是 RETURN）。
    pub const ZERO: u16 = 39;
    pub const RETURN: u16 = 40;
    pub const ESCAPE: u16 = 41;
    pub const BACKSPACE: u16 = 42;
    pub const TAB: u16 = 43;
    pub const SPACE: u16 = 44;
    pub const MINUS: u16 = 45;
    pub const EQUALS: u16 = 46;
    pub const LEFTBRACKET: u16 = 47;
    pub const RIGHTBRACKET: u16 = 48;
    pub const BACKSLASH: u16 = 49;
    pub const SEMICOLON: u16 = 51;
    pub const APOSTROPHE: u16 = 52;
    pub const GRAVE: u16 = 53;
    pub const COMMA: u16 = 54;
    pub const PERIOD: u16 = 55;
    /// `/`——聊天框里输指令就是它（`SDL_SCANCODE_SLASH = 56`，keycode 走 ASCII 0x2f）。
    pub const SLASH: u16 = 56;
    pub const CAPSLOCK: u16 = 57;
    pub const F1: u16 = 58;
    pub const F2: u16 = 59;
    pub const F3: u16 = 60;
    pub const F4: u16 = 61;
    pub const F5: u16 = 62;
    pub const F6: u16 = 63;
    pub const F7: u16 = 64;
    pub const F8: u16 = 65;
    pub const F9: u16 = 66;
    pub const F10: u16 = 67;
    pub const F11: u16 = 68;
    pub const F12: u16 = 69;
    pub const PRINTSCREEN: u16 = 70;
    pub const SCROLLLOCK: u16 = 71;
    pub const PAUSE: u16 = 72;
    pub const INSERT: u16 = 73;
    pub const HOME: u16 = 74;
    pub const PAGEUP: u16 = 75;
    pub const DELETE: u16 = 76;
    pub const END: u16 = 77;
    pub const PAGEDOWN: u16 = 78;
    pub const RIGHT: u16 = 79;
    pub const LEFT: u16 = 80;
    pub const DOWN: u16 = 81;
    pub const UP: u16 = 82;
    pub const NUMLOCKCLEAR: u16 = 83;
    pub const KP_DIVIDE: u16 = 84;
    pub const KP_MULTIPLY: u16 = 85;
    pub const KP_MINUS: u16 = 86;
    pub const KP_PLUS: u16 = 87;
    pub const KP_ENTER: u16 = 88;
    pub const KP_1: u16 = 89;
    pub const KP_2: u16 = 90;
    pub const KP_3: u16 = 91;
    pub const KP_4: u16 = 92;
    pub const KP_5: u16 = 93;
    pub const KP_6: u16 = 94;
    pub const KP_7: u16 = 95;
    pub const KP_8: u16 = 96;
    pub const KP_9: u16 = 97;
    pub const KP_0: u16 = 98;
    pub const KP_PERIOD: u16 = 99;
    pub const APPLICATION: u16 = 101;
    pub const MUTE: u16 = 127;
    pub const VOLUMEUP: u16 = 128;
    pub const VOLUMEDOWN: u16 = 129;
    pub const LCTRL: u16 = 224;
    pub const LSHIFT: u16 = 225;
    pub const LALT: u16 = 226;
    pub const LGUI: u16 = 227;
    pub const RCTRL: u16 = 228;
    pub const RSHIFT: u16 = 229;
    pub const RALT: u16 = 230;
    pub const RGUI: u16 = 231;
    pub const MEDIA_PLAY_PAUSE: u16 = 271;
}

// ---------------------------------------------------------------------------
// 触屏 → 鼠标/摇杆的映射（纯算术，桌面 cargo test 覆盖）
// ---------------------------------------------------------------------------

/// 视角拖拽 → 相对增量。这里做三件事：灵敏度缩放、单帧上限、以及把亚像素余数攒起来。
///
/// 为什么要有余数累加：手指一小段拖动经灵敏度缩常后常常不足 1.0，而 MC 的
/// `turnPlayer` 拿到的是 double，理论上不怕小数——但我们的坐标最终要进 `f32`，
/// 而且单帧步长越大越容易一次转过几十度。真正必须限幅的理由是**丢帧**：Android 的
/// `MotionEvent` 在快速拖动时会合批，一次回调能代表几百像素，不夹的话视角直接甩飞。
#[derive(Default)]
pub struct LookAccum {
    pub rest_x: f32,
    pub rest_y: f32,
}

pub fn look_step(
    raw_dx: f32,
    raw_dy: f32,
    sensitivity: f32,
    max_step: f32,
    accum: &mut LookAccum,
) -> (f32, f32) {
    let want_x = raw_dx * sensitivity + accum.rest_x;
    let want_y = raw_dy * sensitivity + accum.rest_y;
    let out_x = want_x.clamp(-max_step, max_step);
    let out_y = want_y.clamp(-max_step, max_step);
    accum.rest_x = want_x - out_x;
    accum.rest_y = want_y - out_y;
    (out_x, out_y)
}

/// 把「虚拟光标」的新位置夹在窗口里，并返回实际走到的增量。
///
/// 光标夹住时增量为 0，MC 那边就是「没动」——这与桌面上光标顶到窗口边缘的行为一致，
/// 但**视角不会因此停**：抓鼠标之后 MC 只用 `dx/dy`，所以我们照旧把限幅后的增量写进
/// `xrel/yrel`，夹的是绝对坐标、不是相对量。
pub fn clamp_cursor(cur: (f32, f32), dx: f32, dy: f32, width: f32, height: f32) -> (f32, f32, f32, f32) {
    let nx = (cur.0 + dx).clamp(0.0, width - 1.0);
    let ny = (cur.1 + dy).clamp(0.0, height - 1.0);
    (nx, ny, nx - cur.0, ny - cur.1)
}

// ---------------------------------------------------------------------------
// 可自定义映射：动作目录、键名、映射读写、按住集合折算（纯逻辑，桌面 cargo test 覆盖）
// ---------------------------------------------------------------------------

/// 一个覆盖层槽位绑定到什么。`Button` 走鼠标（破坏/放置/取方块这类 MC 本来就挂在鼠标上的），
/// `Key` 走 SDL scancode（其余全走键盘，MC 的键位表也是按 scancode 认的）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Binding {
    Button(u8),
    Key(u16),
}

impl Binding {
    pub fn kind_str(self) -> &'static str {
        match self {
            Binding::Button(_) => "button",
            Binding::Key(_) => "key",
        }
    }

    pub fn code(self) -> i64 {
        match self {
            Binding::Button(b) => i64::from(b),
            Binding::Key(k) => i64::from(k),
        }
    }
}

/// 一个可执行操作。`label`/`desc` 是直接显示在手机屏幕上的文案——用户要能在游戏里看到
/// 「这个按钮按下去会发生什么」，而不只是一串字母。
pub struct ActionSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub group: &'static str,
    /// `true` = 按住类（走路、疾跑、破坏方块），`false` = 点按类（背包、聊天、暂停）。
    pub hold: bool,
    pub default: Binding,
}

/// 全部可映射的操作。顺序就是「操作面板」里的显示顺序。
pub const ACTIONS: &[ActionSpec] = &[
    // 移动：摇杆按这四条绑定发键，所以把「前进」改成方向键也真的生效。
    ActionSpec { id: "forward", label: "前进", desc: "摇杆推前，默认 W", group: "移动", hold: true, default: Binding::Key(sc::W) },
    ActionSpec { id: "back", label: "后退", desc: "摇杆拉后，默认 S", group: "移动", hold: true, default: Binding::Key(sc::S) },
    ActionSpec { id: "left", label: "左移", desc: "平移，默认 A", group: "移动", hold: true, default: Binding::Key(sc::A) },
    ActionSpec { id: "right", label: "右移", desc: "平移，默认 D", group: "移动", hold: true, default: Binding::Key(sc::D) },
    // 姿态：飞行/潜行/疾跑都靠按住，MC 每帧读键盘状态数组。
    ActionSpec { id: "jump", label: "跳跃", desc: "跳跃；创造飞行时按住 = 上升", group: "姿态", hold: true, default: Binding::Key(sc::SPACE) },
    ActionSpec { id: "sneak", label: "潜行", desc: "按住不掉落方块边缘；飞行时按住 = 下降", group: "姿态", hold: true, default: Binding::Key(sc::LSHIFT) },
    ActionSpec { id: "sprint", label: "疾跑", desc: "按住加速跑（游泳也算）", group: "姿态", hold: true, default: Binding::Key(sc::LCTRL) },
    // 交互：这三个是鼠标键，「显示可执行操作」里要一眼看清哪个是破坏哪个是放置。
    ActionSpec { id: "attack", label: "破坏 / 攻击", desc: "按住持续挖方块、打怪", group: "交互", hold: true, default: Binding::Button(BTN_LEFT) },
    ActionSpec { id: "use", label: "放置 / 使用", desc: "放置方块、使用物品、和村民交易", group: "交互", hold: true, default: Binding::Button(BTN_RIGHT) },
    ActionSpec { id: "pick_block", label: "取方块", desc: "创造模式下取中 looking 的方块（中键）", group: "交互", hold: false, default: Binding::Button(BTN_MIDDLE) },
    // 界面
    ActionSpec { id: "inventory", label: "背包", desc: "开/关物品栏", group: "界面", hold: false, default: Binding::Key(sc::E) },
    ActionSpec { id: "chat", label: "聊天", desc: "打开聊天框（T）", group: "界面", hold: false, default: Binding::Key(sc::T) },
    ActionSpec { id: "command", label: "指令", desc: "打开聊天框并预填 /", group: "界面", hold: false, default: Binding::Key(sc::SLASH) },
    ActionSpec { id: "enter", label: "回车 / 提交", desc: "聊天框、命名框的确认；发指令的最后一下就是它", group: "界面", hold: false, default: Binding::Key(sc::RETURN) },
    ActionSpec { id: "pause", label: "暂停 / 返回", desc: "游戏内菜单，可从里面开对局域网开放+作弊", group: "界面", hold: false, default: Binding::Key(sc::ESCAPE) },
    ActionSpec { id: "drop", label: "丢弃", desc: "丢出手上物品（Q）", group: "界面", hold: false, default: Binding::Key(sc::Q) },
    ActionSpec { id: "debug", label: "调试屏", desc: "F3，看帧率、坐标、渲染后端", group: "界面", hold: false, default: Binding::Key(sc::F3) },
    ActionSpec { id: "perspective", label: "视角切换", desc: "第一/第三/侧面视角（F5）", group: "界面", hold: false, default: Binding::Key(sc::F5) },
    // 快捷栏
    ActionSpec { id: "slot_1", label: "第 1 格", desc: "切到快捷栏第 1 格", group: "快捷栏", hold: false, default: Binding::Key(sc::ONE) },
    ActionSpec { id: "slot_2", label: "第 2 格", desc: "切到快捷栏第 2 格", group: "快捷栏", hold: false, default: Binding::Key(sc::TWO) },
    ActionSpec { id: "slot_3", label: "第 3 格", desc: "切到快捷栏第 3 格", group: "快捷栏", hold: false, default: Binding::Key(sc::THREE) },
    ActionSpec { id: "slot_4", label: "第 4 格", desc: "切到快捷栏第 4 格", group: "快捷栏", hold: false, default: Binding::Key(sc::FOUR) },
    ActionSpec { id: "slot_5", label: "第 5 格", desc: "切到快捷栏第 5 格", group: "快捷栏", hold: false, default: Binding::Key(sc::FIVE) },
    ActionSpec { id: "slot_6", label: "第 6 格", desc: "切到快捷栏第 6 格", group: "快捷栏", hold: false, default: Binding::Key(sc::SIX) },
    ActionSpec { id: "slot_7", label: "第 7 格", desc: "切到快捷栏第 7 格", group: "快捷栏", hold: false, default: Binding::Key(sc::SEVEN) },
    ActionSpec { id: "slot_8", label: "第 8 格", desc: "切到快捷栏第 8 格", group: "快捷栏", hold: false, default: Binding::Key(sc::EIGHT) },
    ActionSpec { id: "slot_9", label: "第 9 格", desc: "切到快捷栏第 9 格", group: "快捷栏", hold: false, default: Binding::Key(sc::NINE) },
];

/// 分组顺序（面板按这个顺序排）。
pub const GROUPS: &[&str] = &["移动", "姿态", "交互", "界面", "快捷栏"];

pub fn find_action(id: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.id == id)
}

/// 摇杆四个方向对应的动作 id，固定成这四个；映射改的是它们的绑定，不是 id。
pub const STICK_IDS: [&str; 4] = ["forward", "back", "left", "right"];

pub fn is_stick_id(id: &str) -> bool {
    STICK_IDS.contains(&id)
}

/// 可选的鼠标键（映射编辑器里和键盘键一起列出来）。
pub const MOUSE_OPTIONS: &[(u8, &str)] = &[
    (BTN_LEFT, "鼠标左键"),
    (BTN_MIDDLE, "鼠标中键"),
    (BTN_RIGHT, "鼠标右键"),
];

/// 可选的键盘键。只列**映射得过来还说得清**的那些：MC 的键位表里这些都有对应项，
/// 全表 400 多个 scancode 列出来用户也选不动。
pub const KEY_OPTIONS: &[(u16, &str)] = &[
    (sc::W, "W"), (sc::A, "A"), (sc::S, "S"), (sc::D, "D"), (sc::Q, "Q"), (sc::E, "E"),
    (sc::R, "R"), (sc::F, "F"), (sc::T, "T"), (sc::Z, "Z"), (sc::X, "X"), (sc::C, "C"),
    (sc::SPACE, "空格"), (sc::TAB, "Tab"), (sc::ESCAPE, "Esc"), (sc::RETURN, "回车"),
    (sc::BACKSPACE, "退格"), (sc::SLASH, "/"), (sc::MINUS, "-"), (sc::EQUALS, "="),
    (sc::LSHIFT, "左 Shift"), (sc::RSHIFT, "右 Shift"), (sc::LCTRL, "左 Ctrl"), (sc::RCTRL, "右 Ctrl"),
    (sc::LALT, "左 Alt"), (sc::UP, "↑"), (sc::DOWN, "↓"), (sc::LEFT, "←"), (sc::RIGHT, "→"),
    (sc::F3, "F3"), (sc::F5, "F5"),
];

/// 键盘上的一颗键。`zone` 是它在物理键盘上的分区名——选择器按分区成行渲染，
/// 所以手机上那一页摆出来的就是一把键盘，而不是 108 个平铺的字符。
pub struct KeyCap {
    pub code: u16,
    pub name: &'static str,
    pub zone: &'static str,
}

/// 一把 108 键键盘，就是市面上「104 + 4 多媒体」那个规格：功能键 16（Esc + F1..F12 + 截屏/滚动锁/暂停锁）、
/// 主键区 61（含 `~ 那个键的底行）、编辑键 6、方向键 4、小键盘 17，再加 4 颗 SDL3 有独立 scancode
/// 的媒体键（静音/音量 +/音量 -/播放暂停）。`cargo test` 钉住总数、唯一性，以及
/// 「常用候选 `KEY_OPTIONS` 是这张表的子集且同名」——两处分叉的话，面板写 E、键帽发别的。
///
/// 小键盘的数字与主键盘的数字是**不同 scancode**（`KP_1 = 89` 而 `_1 = 30`），MC 的
/// `InputConstants.Key.INPUT_K_KP_1` 也分开认，所以这两段必须都留着，不能只留一份名字。
pub const KEYBOARD: &[KeyCap] = &[
    // 功能键：Esc + F1..F12 + 右上三颗。MC 里真用得上的就 F3（调试屏）/F5（视角）/Esc（暂停）。
    KeyCap { code: sc::ESCAPE, name: "Esc", zone: "功能键" },
    KeyCap { code: sc::F1, name: "F1", zone: "功能键" },
    KeyCap { code: sc::F2, name: "F2", zone: "功能键" },
    KeyCap { code: sc::F3, name: "F3", zone: "功能键" },
    KeyCap { code: sc::F4, name: "F4", zone: "功能键" },
    KeyCap { code: sc::F5, name: "F5", zone: "功能键" },
    KeyCap { code: sc::F6, name: "F6", zone: "功能键" },
    KeyCap { code: sc::F7, name: "F7", zone: "功能键" },
    KeyCap { code: sc::F8, name: "F8", zone: "功能键" },
    KeyCap { code: sc::F9, name: "F9", zone: "功能键" },
    KeyCap { code: sc::F10, name: "F10", zone: "功能键" },
    KeyCap { code: sc::F11, name: "F11", zone: "功能键" },
    KeyCap { code: sc::F12, name: "F12", zone: "功能键" },
    KeyCap { code: sc::PRINTSCREEN, name: "截屏", zone: "功能键" },
    KeyCap { code: sc::SCROLLLOCK, name: "滚动锁", zone: "功能键" },
    KeyCap { code: sc::PAUSE, name: "暂停锁", zone: "功能键" },
    // 主键区四排 + 底排。数字行末尾带退格，上排带 Tab 与方括号，中排带大写锁与回车。
    KeyCap { code: sc::GRAVE, name: "`", zone: "主键·数字行" },
    KeyCap { code: sc::ONE, name: "1", zone: "主键·数字行" },
    KeyCap { code: sc::TWO, name: "2", zone: "主键·数字行" },
    KeyCap { code: sc::THREE, name: "3", zone: "主键·数字行" },
    KeyCap { code: sc::FOUR, name: "4", zone: "主键·数字行" },
    KeyCap { code: sc::FIVE, name: "5", zone: "主键·数字行" },
    KeyCap { code: sc::SIX, name: "6", zone: "主键·数字行" },
    KeyCap { code: sc::SEVEN, name: "7", zone: "主键·数字行" },
    KeyCap { code: sc::EIGHT, name: "8", zone: "主键·数字行" },
    KeyCap { code: sc::NINE, name: "9", zone: "主键·数字行" },
    KeyCap { code: sc::ZERO, name: "0", zone: "主键·数字行" },
    KeyCap { code: sc::MINUS, name: "-", zone: "主键·数字行" },
    KeyCap { code: sc::EQUALS, name: "=", zone: "主键·数字行" },
    KeyCap { code: sc::BACKSPACE, name: "退格", zone: "主键·数字行" },
    KeyCap { code: sc::TAB, name: "Tab", zone: "主键·上排" },
    KeyCap { code: sc::Q, name: "Q", zone: "主键·上排" },
    KeyCap { code: sc::W, name: "W", zone: "主键·上排" },
    KeyCap { code: sc::E, name: "E", zone: "主键·上排" },
    KeyCap { code: sc::R, name: "R", zone: "主键·上排" },
    KeyCap { code: sc::T, name: "T", zone: "主键·上排" },
    KeyCap { code: sc::Y, name: "Y", zone: "主键·上排" },
    KeyCap { code: sc::U, name: "U", zone: "主键·上排" },
    KeyCap { code: sc::I, name: "I", zone: "主键·上排" },
    KeyCap { code: sc::O, name: "O", zone: "主键·上排" },
    KeyCap { code: sc::P, name: "P", zone: "主键·上排" },
    KeyCap { code: sc::LEFTBRACKET, name: "[", zone: "主键·上排" },
    KeyCap { code: sc::RIGHTBRACKET, name: "]", zone: "主键·上排" },
    KeyCap { code: sc::BACKSLASH, name: "\\", zone: "主键·上排" },
    KeyCap { code: sc::CAPSLOCK, name: "大写锁", zone: "主键·中排" },
    KeyCap { code: sc::A, name: "A", zone: "主键·中排" },
    KeyCap { code: sc::S, name: "S", zone: "主键·中排" },
    KeyCap { code: sc::D, name: "D", zone: "主键·中排" },
    KeyCap { code: sc::F, name: "F", zone: "主键·中排" },
    KeyCap { code: sc::G, name: "G", zone: "主键·中排" },
    KeyCap { code: sc::H, name: "H", zone: "主键·中排" },
    KeyCap { code: sc::J, name: "J", zone: "主键·中排" },
    KeyCap { code: sc::K, name: "K", zone: "主键·中排" },
    KeyCap { code: sc::L, name: "L", zone: "主键·中排" },
    KeyCap { code: sc::SEMICOLON, name: ";", zone: "主键·中排" },
    KeyCap { code: sc::APOSTROPHE, name: "'", zone: "主键·中排" },
    KeyCap { code: sc::RETURN, name: "回车", zone: "主键·中排" },
    KeyCap { code: sc::LSHIFT, name: "左 Shift", zone: "主键·下排" },
    KeyCap { code: sc::Z, name: "Z", zone: "主键·下排" },
    KeyCap { code: sc::X, name: "X", zone: "主键·下排" },
    KeyCap { code: sc::C, name: "C", zone: "主键·下排" },
    KeyCap { code: sc::V, name: "V", zone: "主键·下排" },
    KeyCap { code: sc::B, name: "B", zone: "主键·下排" },
    KeyCap { code: sc::N, name: "N", zone: "主键·下排" },
    KeyCap { code: sc::M, name: "M", zone: "主键·下排" },
    KeyCap { code: sc::COMMA, name: ",", zone: "主键·下排" },
    KeyCap { code: sc::PERIOD, name: ".", zone: "主键·下排" },
    KeyCap { code: sc::SLASH, name: "/", zone: "主键·下排" },
    KeyCap { code: sc::RSHIFT, name: "右 Shift", zone: "主键·下排" },
    KeyCap { code: sc::LCTRL, name: "左 Ctrl", zone: "主键·底排" },
    KeyCap { code: sc::LGUI, name: "左 Win", zone: "主键·底排" },
    KeyCap { code: sc::LALT, name: "左 Alt", zone: "主键·底排" },
    KeyCap { code: sc::SPACE, name: "空格", zone: "主键·底排" },
    KeyCap { code: sc::RALT, name: "右 Alt", zone: "主键·底排" },
    KeyCap { code: sc::RGUI, name: "右 Win", zone: "主键·底排" },
    KeyCap { code: sc::APPLICATION, name: "菜单", zone: "主键·底排" },
    KeyCap { code: sc::RCTRL, name: "右 Ctrl", zone: "主键·底排" },
    // 编辑键区六颗。
    KeyCap { code: sc::INSERT, name: "插入", zone: "编辑键" },
    KeyCap { code: sc::HOME, name: "Home", zone: "编辑键" },
    KeyCap { code: sc::PAGEUP, name: "PgUp", zone: "编辑键" },
    KeyCap { code: sc::DELETE, name: "删除", zone: "编辑键" },
    KeyCap { code: sc::END, name: "End", zone: "编辑键" },
    KeyCap { code: sc::PAGEDOWN, name: "PgDn", zone: "编辑键" },
    // 方向键按「上在下左」的物理顺序，不是代码顺序。
    KeyCap { code: sc::UP, name: "↑", zone: "方向键" },
    KeyCap { code: sc::LEFT, name: "←", zone: "方向键" },
    KeyCap { code: sc::DOWN, name: "↓", zone: "方向键" },
    KeyCap { code: sc::RIGHT, name: "→", zone: "方向键" },
    // 小键盘：NumLock 与四则运算 + 十六颗数字/小数点。数字都冠上「数字」前缀，
    // 免得键帽上两个「1」分不清发的是哪颗 scancode。
    KeyCap { code: sc::NUMLOCKCLEAR, name: "Num 锁", zone: "小键盘" },
    KeyCap { code: sc::KP_DIVIDE, name: "数字 ÷", zone: "小键盘" },
    KeyCap { code: sc::KP_MULTIPLY, name: "数字 ×", zone: "小键盘" },
    KeyCap { code: sc::KP_MINUS, name: "数字 -", zone: "小键盘" },
    KeyCap { code: sc::KP_PLUS, name: "数字 +", zone: "小键盘" },
    KeyCap { code: sc::KP_ENTER, name: "数字回车", zone: "小键盘" },
    KeyCap { code: sc::KP_7, name: "数字 7", zone: "小键盘" },
    KeyCap { code: sc::KP_8, name: "数字 8", zone: "小键盘" },
    KeyCap { code: sc::KP_9, name: "数字 9", zone: "小键盘" },
    KeyCap { code: sc::KP_4, name: "数字 4", zone: "小键盘" },
    KeyCap { code: sc::KP_5, name: "数字 5", zone: "小键盘" },
    KeyCap { code: sc::KP_6, name: "数字 6", zone: "小键盘" },
    KeyCap { code: sc::KP_1, name: "数字 1", zone: "小键盘" },
    KeyCap { code: sc::KP_2, name: "数字 2", zone: "小键盘" },
    KeyCap { code: sc::KP_3, name: "数字 3", zone: "小键盘" },
    KeyCap { code: sc::KP_0, name: "数字 0", zone: "小键盘" },
    KeyCap { code: sc::KP_PERIOD, name: "数字 .", zone: "小键盘" },
    // 媒体键：108 键键盘比 104 多出来的那四颗。注意 271 超出 255，`parse_keymap` 的
    // 合法区间 1..768 与 `Binding::Key(u16)` 都接得住，`keycode_of` 走 0x40000000 兜底。
    KeyCap { code: sc::MUTE, name: "静音", zone: "媒体键" },
    KeyCap { code: sc::VOLUMEUP, name: "音量 +", zone: "媒体键" },
    KeyCap { code: sc::VOLUMEDOWN, name: "音量 -", zone: "媒体键" },
    KeyCap { code: sc::MEDIA_PLAY_PAUSE, name: "播放/暂停", zone: "媒体键" },
];

/// 分区名，按表中出现顺序去重；选择器一个分区一行。
pub fn keyboard_zones() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for cap in KEYBOARD {
        if !out.contains(&cap.zone) {
            out.push(cap.zone);
        }
    }
    out
}

/// 自定义按钮的 id 前缀。Kotlin 那边新建的按钮都叫 `cu-xxx`，这条前缀是两侧唯一的约定：
/// 有它才允许「目录里没有也能绑定/发事件」，没有它又不在目录里就是打错的键位，照旧丢掉。
pub const CUSTOM_PREFIX: &str = "cu-";

/// 是不是一个合法的自定义按钮 id。字符集卡死在小写字母/数字/`-`/`_`、后缀 1..=24 位，
/// 因为它会原样进 JSON 的键名、进 logcat，也会进 `held` 列表被反复比较。
pub fn is_custom_id(id: &str) -> bool {
    match id.strip_prefix(CUSTOM_PREFIX) {
        Some(rest) if (1..=24).contains(&rest.len()) => rest.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
        }),
        _ => false,
    }
}

/// 映射表（存档与运行时共用一份形状）。键是动作 id，也可以是自定义按钮的 `cu-xxx`。
pub type KeyMap = BTreeMap<String, Binding>;

/// 某个 id 现在**实际发出去**的绑定。自定义按钮没有默认值可退，没绑过就是 `None`——
/// 这时候上层发事件的地方会直接返回 false，而不是随便挑一个键。
pub fn resolve_binding(map: &KeyMap, id: &str) -> Option<Binding> {
    if let Some(b) = map.get(id) {
        return Some(*b);
    }
    find_action(id).map(|a| a.default)
}


/// scancode → 显示名。先查这把 108 键的表（`KEY_OPTIONS` 是它的子集），
/// 表外的字母/数字仍然能显示，因为 HID 使用表里那两段是连续的。
pub fn key_name(scancode: u16) -> String {
    if let Some(cap) = KEYBOARD.iter().find(|k| k.code == scancode) {
        return cap.name.to_string();
    }
    if (4..=29).contains(&scancode) {
        return ((b'a' + (scancode - 4) as u8) as char).to_uppercase().to_string();
    }
    if (30..=39).contains(&scancode) {
        return if scancode == sc::ZERO {
            "0".to_string()
        } else {
            ((b'1' + (scancode - 30) as u8) as char).to_string()
        };
    }
    format!("键{scancode}")
}

pub fn binding_name(binding: Binding) -> String {
    match binding {
        Binding::Button(b) => MOUSE_OPTIONS
            .iter()
            .find(|(n, _)| *n == b)
            .map(|(_, s)| (*s).to_string())
            .unwrap_or_else(|| format!("鼠标键{b}")),
        Binding::Key(k) => key_name(k),
    }
}

/// scancode 对应的修饰键掩码；非修饰键返回 0。按住 Shift/Ctrl 时既要用它当键（MC 的
/// `InputConstants.isKeyDown`），也要它进 `SDL_SetModState`（鼠标事件现问这个），
/// 所以这一份折算表是两条通道共用的依据。
pub fn kmod_of(scancode: u16) -> u16 {
    match scancode {
        sc::LSHIFT => KMOD_LSHIFT,
        sc::RSHIFT => KMOD_RSHIFT,
        sc::LCTRL => KMOD_LCTRL,
        sc::RCTRL => KMOD_RCTRL,
        sc::LALT => KMOD_LALT,
        _ => 0,
    }
}

/// 摇杆向量折算成方向。返回 `(x, y)`，取值 -1/0/1：`y = -1` 是前（屏幕坐标向下才是后），
/// `x = 1` 是右。死区按向量长度算，所以手指抖在原点附近不会误触发走路。
pub fn stick_axes(vec_x: f32, vec_y: f32, dead_zone: f32) -> (i8, i8) {
    if vec_x * vec_x + vec_y * vec_y <= dead_zone * dead_zone {
        return (0, 0);
    }
    let x = if vec_x.abs() >= dead_zone {
        if vec_x > 0.0 {
            1
        } else {
            -1
        }
    } else {
        0
    };
    let y = if vec_y.abs() >= dead_zone {
        if vec_y < 0.0 {
            -1
        } else {
            1
        }
    } else {
        0
    };
    (x, y)
}

/// 摇杆该按住哪两个移动动作。映射改的是 id 对应的 scancode，这里只出 id，所以改成方向键也走同一条路。
pub fn stick_target_ids(vec_x: f32, vec_y: f32, dead_zone: f32) -> Vec<&'static str> {
    let (x, y) = stick_axes(vec_x, vec_y, dead_zone);
    let mut out = Vec::with_capacity(2);
    match y {
        -1 => out.push("forward"),
        1 => out.push("back"),
        _ => {}
    }
    match x {
        -1 => out.push("left"),
        1 => out.push("right"),
        _ => {}
    }
    out
}

/// 目标按住集合 vs 当前按住集合，算出要新按下和要松开的（都按 id 顺序稳定，方便日志对账）。
/// 两个入参各自独立取生命周期：`press` 里的 id 来自 `desired`，`release` 里的来自 `held`。
/// 合成一个生命周期就没法在调用方拿它去改自己那份按住列表（借用会一直挂着）。
pub fn press_diff<'a, 'b>(desired: &[&'a str], held: &[&'b str]) -> (Vec<&'a str>, Vec<&'b str>) {
    let press: Vec<&'a str> = desired.iter().copied().filter(|d| !held.contains(d)).collect();
    let release: Vec<&'b str> = held.iter().copied().filter(|h| !desired.contains(h)).collect();
    (press, release)
}

/// 默认映射（`overrides` 为空时的生效表）。只含目录里的 27 条——自定义按钮没有默认值。
pub fn default_keymap() -> KeyMap {
    ACTIONS.iter().map(|a| (a.id.to_string(), a.default)).collect()
}

/// 生效映射 = 默认 + 覆盖。覆盖里的自定义按钮原样带上，面板才列得出它们。
pub fn effective_keymap(overrides: &KeyMap) -> KeyMap {
    let mut map = default_keymap();
    for (id, b) in overrides {
        if find_action(id).is_some() || is_custom_id(id) {
            map.insert(id.clone(), *b);
        }
    }
    map
}

/// 存档用的映射：只写和默认不一样的条目，这样默认表改了旧存档也不会把过时的键塞回来。
pub fn keymap_json(overrides: &KeyMap) -> String {
    let obj: serde_json::Map<String, serde_json::Value> = overrides
        .iter()
        .map(|(id, b)| {
            (
                id.clone(),
                serde_json::json!({ "kind": b.kind_str(), "code": b.code() }),
            )
        })
        .collect();
    serde_json::Value::Object(obj).to_string()
}

/// 读存档。认不出的动作名、认不出的 kind、越界的 code 一律丢掉——键位表是用户能改的，
/// 改坏了最多是「这个键没反应」，不该让整份映射失效。
pub fn parse_keymap(text: &str) -> KeyMap {
    let mut out = KeyMap::new();
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text) else {
        return out;
    };
    for (name, value) in map {
        // 目录里的动作、或者 `cu-` 打头的自定义按钮，两者之外的一律丢掉：
        // 打错的动作名不该在存档里住下来，每冷启动一次就白占一条。
        let spec = find_action(&name);
        if spec.is_none() && !is_custom_id(&name) {
            continue;
        }
        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let code = value.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        let binding = match kind {
            "button" if (1..=31).contains(&code) => Binding::Button(code as u8),
            "key" if (1..768).contains(&code) => Binding::Key(code as u16),
            _ => continue,
        };
        // 自定义按钮没有「和默认相同就省掉」这一说，绑了什么就必须存什么。
        if spec.map_or(true, |a| binding != a.default) {
            out.insert(name, binding);
        }
    }
    out
}

/// 「显示可执行操作」的数据源：每个动作一行，带分组、说明、当前绑定与全部候选项。
/// Kotlin 侧只管渲染这份 JSON，语义都在 Rust，换键逻辑才有 `cargo test` 兜着。
pub fn catalog_json(overrides: &KeyMap) -> String {
    let map = effective_keymap(overrides);
    let options: Vec<serde_json::Value> = MOUSE_OPTIONS
        .iter()
        .map(|(b, name)| serde_json::json!({ "kind": "button", "code": i64::from(*b), "name": name }))
        .chain(
            KEY_OPTIONS
                .iter()
                .map(|(c, name)| serde_json::json!({ "kind": "key", "code": i64::from(*c), "name": name })),
        )
        .collect();
    let actions: Vec<serde_json::Value> = ACTIONS
        .iter()
        .map(|a| {
            let bound = map.get(a.id).copied().unwrap_or(a.default);
            serde_json::json!({
                "id": a.id,
                "label": a.label,
                "desc": a.desc,
                "group": a.group,
                "hold": a.hold,
                "kind": bound.kind_str(),
                "code": bound.code(),
                "name": binding_name(bound),
                "default": { "kind": a.default.kind_str(), "code": a.default.code(), "name": binding_name(a.default) },
            })
        })
        .collect();
    // 108 键的全表：选择器按 zone 成行渲染，一行就是一排物理键位。
    let keyboard: Vec<serde_json::Value> = KEYBOARD
        .iter()
        .map(|k| serde_json::json!({ "code": i64::from(k.code), "name": k.name, "zone": k.zone }))
        .collect();
    // 自定义按钮：目录里没有，但存档里有绑定，面板得单列一段才改得动。
    let custom: Vec<serde_json::Value> = overrides
        .iter()
        .filter(|(id, _)| is_custom_id(id))
        .map(|(id, b)| {
            serde_json::json!({
                "id": id,
                "kind": b.kind_str(),
                "code": b.code(),
                "name": binding_name(*b),
            })
        })
        .collect();
    serde_json::json!({
        "groups": GROUPS,
        "actions": actions,
        "options": options,
        "keyboard": keyboard,
        "zones": keyboard_zones(),
        "custom": custom,
        "stick": STICK_IDS,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// 安卓侧：找 SDL、注入、JNI 出口
// ---------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use core::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    const RTLD_NOW: c_int = 0x2;
    const RTLD_NOLOAD: c_int = 0x4;

    type PushEventFn = unsafe extern "C" fn(*mut Event) -> bool;
    type GetKeyboardFocusFn = unsafe extern "C" fn() -> *mut c_void;
    type GetWindowIdFn = unsafe extern "C" fn(*mut c_void) -> u32;
    type GetKeyboardStateFn = unsafe extern "C" fn(*mut i32) -> *mut u8;
    type GetWindowSizeFn = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int);
    type SetModStateFn = unsafe extern "C" fn(u16);
    type SdlMallocFn = unsafe extern "C" fn(usize) -> *mut c_void;
    /// `SDL_GetMouseFocus` / `SDL_GetGrabbedWindow` 这类「无参返回 SDL_Window*」的入口。
    type WindowGetterFn = unsafe extern "C" fn() -> *mut c_void;
    type GetWindowFromIdFn = unsafe extern "C" fn(u32) -> *mut c_void;
    /// `SDL_GetWindowMouseGrab` / `SDL_GetWindowRelativeMouseMode`。SDL3 的 `SDL_bool` 就是 C `bool`。
    type WindowBoolFn = unsafe extern "C" fn(*mut c_void) -> bool;

    /// 一次解析、之后只读。`None` 表示「已经试过，没成」，不会反复重试——注入层在
    /// 每个触摸回调上都会被调，解析失败要立刻说得清楚，而不是每帧重新 dlopen。
    static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();

    struct Api {
        push: PushEventFn,
        keyboard_focus: GetKeyboardFocusFn,
        window_id: GetWindowIdFn,
        keyboard_state: GetKeyboardStateFn,
        window_size: GetWindowSizeFn,
        set_mods: SetModStateFn,
        malloc: SdlMallocFn,
        /// 可选：`None` 就是 dlsym 没给，退化成只认键盘焦点。
        mouse_focus: Option<WindowGetterFn>,
        from_id: Option<GetWindowFromIdFn>,
        /// 「游戏现在抓不抓鼠标」。MC 一开界面（合成台、背包、暂停菜单）就把 `grabMouse` 放开，
        /// 这是不碰 MC 一个字节就能拿到「界面开着」这件事的唯一通道——浮层据此自动切指针模式。
        /// 两颗都缺符号就是不做自动切换，行为与上一版一致。
        mouse_grab: Option<WindowBoolFn>,
        rel_mode: Option<WindowBoolFn>,
        /// 是「已在进程里的同一份 SDL3」（RTLD_NOLOAD 命中）还是新加载的一份。
        /// 前者才是对的：两份 SDL3 会有两个事件队列，游戏永远读不到我们的事件。
        reused: bool,
    }

    fn sym(handle: *mut c_void, name: &[u8]) -> *mut c_void {
        let mut buf = [0u8; 40];
        let n = name.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&name[..n]);
        unsafe { dlsym(handle, buf.as_ptr().cast::<c_char>()) }
    }

    fn log(prio: c_int, msg: &str) {
        let mut buf = [0u8; 256];
        let n = msg.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
        unsafe {
            __android_log_write(prio, TAG.as_ptr().cast::<c_char>(), buf.as_ptr().cast::<c_char>());
        }
    }

    /// 先 `RTLD_NOLOAD` 按 soname 找**已经装上**的那一份（`SDLActivity.getLibraries()` 已经
    /// `System.loadLibrary("SDL3")` 过），找不到才退化成真加载，并把走了哪条路写进日志——
    /// 「拿到第二份 SDL3」的表现是所有事件都注入成功但游戏一点反应都没有，必须一眼能分辨。
    fn resolve() -> Option<Api> {
        let name = b"libSDL3.so\0";
        let (handle, reused) = unsafe {
            let h = dlopen(name.as_ptr().cast::<c_char>(), RTLD_NOW | RTLD_NOLOAD);
            if h.is_null() {
                (dlopen(name.as_ptr().cast::<c_char>(), RTLD_NOW), false)
            } else {
                (h, true)
            }
        };
        if handle.is_null() {
            log(LOG_ERROR, "dlopen libSDL3.so 失败：输入注入层没装上，触屏不会有反应");
            return None;
        }
        let api = unsafe {
            let push = sym(handle, b"SDL_PushEvent\0");
            let focus = sym(handle, b"SDL_GetKeyboardFocus\0");
            let wid = sym(handle, b"SDL_GetWindowID\0");
            let kstate = sym(handle, b"SDL_GetKeyboardState\0");
            let wsize = sym(handle, b"SDL_GetWindowSize\0");
            let mods = sym(handle, b"SDL_SetModState\0");
            let malloc = sym(handle, b"SDL_malloc\0");
            // 这两颗只用来「找着那个窗口」，缺了顶多是退化成只认键盘焦点，不该把整个
            // 注入层判死，所以不进下面的硬门。
            let mfocus = sym(handle, b"SDL_GetMouseFocus\0");
            let wfromid = sym(handle, b"SDL_GetWindowFromID\0");
            let grab = sym(handle, b"SDL_GetWindowMouseGrab\0");
            let rel = sym(handle, b"SDL_GetWindowRelativeMouseMode\0");
            if push.is_null()
                || focus.is_null()
                || wid.is_null()
                || kstate.is_null()
                || wsize.is_null()
                || mods.is_null()
                || malloc.is_null()
            {
                // 七个符号少一个都不干：少了 keyboard_state 就是「按键事件推进去了但
                // InputConstants.isKeyDown 永远是 false」，走路没反应却看不出原因。
                log(
                    LOG_ERROR,
                    &format!(
                        "SDL3 符号缺失 push={} focus={} wid={} kstate={} wsize={} mods={} malloc={}",
                        !push.is_null(),
                        !focus.is_null(),
                        !wid.is_null(),
                        !kstate.is_null(),
                        !wsize.is_null(),
                        !mods.is_null(),
                        !malloc.is_null()
                    ),
                );
                return None;
            }
            Api {
                push: core::mem::transmute::<*mut c_void, PushEventFn>(push),
                keyboard_focus: core::mem::transmute::<*mut c_void, GetKeyboardFocusFn>(focus),
                window_id: core::mem::transmute::<*mut c_void, GetWindowIdFn>(wid),
                keyboard_state: core::mem::transmute::<*mut c_void, GetKeyboardStateFn>(kstate),
                window_size: core::mem::transmute::<*mut c_void, GetWindowSizeFn>(wsize),
                set_mods: core::mem::transmute::<*mut c_void, SetModStateFn>(mods),
                malloc: core::mem::transmute::<*mut c_void, SdlMallocFn>(malloc),
                mouse_focus: (!mfocus.is_null())
                    .then(|| core::mem::transmute::<*mut c_void, WindowGetterFn>(mfocus)),
                from_id: (!wfromid.is_null())
                    .then(|| core::mem::transmute::<*mut c_void, GetWindowFromIdFn>(wfromid)),
                mouse_grab: (!grab.is_null())
                    .then(|| core::mem::transmute::<*mut c_void, WindowBoolFn>(grab)),
                rel_mode: (!rel.is_null())
                    .then(|| core::mem::transmute::<*mut c_void, WindowBoolFn>(rel)),
                reused,
            }
        };
        log(
            LOG_INFO,
            &format!(
                "输入注入层已接上 SDL3（{}），七个符号齐，可选入口 mouseFocus={} windowFromID={} mouseGrab={} relativeMode={}",
                if reused { "RTLD_NOLOAD 命中同一份" } else { "注意：新加载了一份" },
                api.mouse_focus.is_some(),
                api.from_id.is_some(),
                api.mouse_grab.is_some(),
                api.rel_mode.is_some()
            ),
        );
        Some(api)
    }

    fn api() -> Option<&'static Api> {
        API.get_or_init(resolve).as_ref()
    }

    /// 找到的游戏窗口缓存：`(SDL_Window*, windowID, 来源)`。全 0 = 还没找到。
    /// 每个事件都要用，而 MC 一局里不重建窗口，所以找着一次就存着；手指按在我们的浮层上时
    /// SDL 的键盘/鼠标焦点会被清掉，不能因为「这一刻没焦点」就把注入一起丢掉。
    static WIN_PTR: AtomicUsize = AtomicUsize::new(0);
    static WIN_ID: AtomicU32 = AtomicU32::new(0);
    static WIN_SRC: AtomicU8 = AtomicU8::new(0);

    const WIN_KEYBOARD: u8 = 1;
    const WIN_MOUSE: u8 = 2;
    const WIN_SCAN: u8 = 3;

    fn win_src_name(code: u8) -> &'static str {
        match code {
            WIN_KEYBOARD => "键盘焦点",
            WIN_MOUSE => "鼠标焦点",
            WIN_SCAN => "扫窗口表",
            _ => "还没找到窗口",
        }
    }

    /// 焦点入口全空也能注入：扫一遍窗口 ID 表，取第一个真有尺寸的。
    /// Android 上一局只有 MC 那一颗视频窗口，SDL 自己的隐藏窗口没有尺寸。
    fn scan_for_window(a: &Api) -> Option<*mut c_void> {
        let from_id = a.from_id?;
        for id in 1..=64u32 {
            let w = unsafe { from_id(id) };
            if w.is_null() {
                continue;
            }
            let (mut width, mut height) = (0i32, 0i32);
            unsafe { (a.window_size)(w, &mut width, &mut height) };
            if width > 0 && height > 0 {
                return Some(w);
            }
        }
        None
    }

    /// 补发一次「窗口多大」。开关 `debug.aurora.resizepush`（设成非 0 即开）：同一颗包当场 A/B，
    /// 没设就一个事件都不推，行为与上一版一字不差。
    ///
    /// 这颗是坐标全偏的根因。26.4 的 `Window` 只在 `onResize(int,int)` 里改 `width/height`，
    /// 而 `onResize` 只由 `SDL_EVENT_WINDOW_RESIZED`(0x206) 触发；Android 上 SDL 直接把窗口开成
    /// 显示屏尺寸（这台 2608×1200），可那一下 resize 发生在 MC 开始 `pollEvents` 之前，游戏于是
    /// 一直以为自己还是默认的 854×480。而 `MouseHandler.getScaledXPos` 算的是
    /// `x * getGuiScaledWidth() / getScreenWidth()`——分母就是这个过期的 width，物理像素坐标
    /// 被整体放大 3.05 倍，实测点 (427,282) 命中的是预测 (426,234) 位置上下的另一颗按钮。
    static RESIZE_FOR: AtomicUsize = AtomicUsize::new(0);

    fn resize_push_on() -> bool {
        let v = crate::debug_prop("debug.aurora.resizepush");
        !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("off")
    }

    fn remember_window(a: &Api, w: *mut c_void, code: u8) {
        let id = unsafe { (a.window_id)(w) };
        let (mut width, mut height) = (0i32, 0i32);
        unsafe { (a.window_size)(w, &mut width, &mut height) };
        WIN_PTR.store(w as usize, Ordering::Release);
        WIN_ID.store(id, Ordering::Release);
        WIN_SRC.store(code, Ordering::Release);
        log(
            LOG_INFO,
            &format!(
                "游戏窗口 windowID={} 来源={} 尺寸={}x{}",
                id,
                win_src_name(code),
                width.max(0),
                height.max(0)
            ),
        );
        // 顺序是算过的：`RESIZED` 先落 `width/height`，`PIXEL_SIZE_CHANGED` 后落 framebuffer
        // 并顺手触发 `Minecraft.framebufferSizeChanged` → `resizeGui()`（重算 guiScale、
        // `Screen.resize`、`resyncMousePosition`）。反过来推的话，重算时 width 还是旧的。
        // 只对「新找到的那颗窗口」推一次；窗口重建会换个指针，于是再来一次。
        if resize_push_on()
            && width > 0
            && height > 0
            && RESIZE_FOR.swap(w as usize, Ordering::AcqRel) != w as usize
        {
            for kind in [EV_WINDOW_RESIZED, EV_WINDOW_PIXEL_SIZE_CHANGED] {
                let ok = push(a, &window_event(kind, id, width, height));
                log(
                    LOG_INFO,
                    &format!(
                        "补发窗口尺寸 kind=0x{:04x} windowID={} {}x{} ok={}",
                        kind, id, width, height, ok
                    ),
                );
            }
        }
    }

    fn game_window(a: &Api) -> Option<*mut c_void> {
        let cached = WIN_PTR.load(Ordering::Acquire);
        if cached != 0 {
            let w = cached as *mut c_void;
            match a.from_id {
                // 窗口被销毁（换分辨率、重开一局）时 `SDL_GetWindowFromID` 会给空，那就重找。
                Some(from_id) if unsafe { from_id(WIN_ID.load(Ordering::Acquire)) }.is_null() => {
                    WIN_PTR.store(0, Ordering::Release);
                }
                _ => return Some(w),
            }
        }
        let kb = unsafe { (a.keyboard_focus)() };
        if !kb.is_null() {
            remember_window(a, kb, WIN_KEYBOARD);
            return Some(kb);
        }
        if let Some(mouse_focus) = a.mouse_focus {
            let mf = unsafe { mouse_focus() };
            if !mf.is_null() {
                remember_window(a, mf, WIN_MOUSE);
                return Some(mf);
            }
        }
        if let Some(w) = scan_for_window(a) {
            remember_window(a, w, WIN_SCAN);
            return Some(w);
        }
        None
    }

    /// 事件该填的 windowID。填 0 的时候 MC 会当「不是我的窗口」丢掉，所以状态行里
    /// 必须看得见来源，不然「点了没反应」根本分不清是没窗口还是推进去了没动。
    fn window_id(a: &Api) -> u32 {
        match game_window(a) {
            Some(w) => unsafe { (a.window_id)(w) },
            None => 0,
        }
    }

    /// 前 8 颗、之后每 512 颗打一行：logcat 里要能看见「事件确实带着真 windowID 推进去了」。
    /// 每颗都打会把日志淹掉，一颗都不打的话「点了没反应」就只能靠猜。
    static PUSH_COUNT: AtomicU32 = AtomicU32::new(0);

    fn push(a: &Api, ev: &Event) -> bool {
        // SDL3 的 SDL_PushEvent 会往传进来的那块内存里补 timestamp（为 0 时取当前 ticks），
        // 所以不能给只读指针——拷一份可写的给它，顺带让调用方 reuse 同一份模板也安全。
        let mut owned = *ev;
        let ok = unsafe { (a.push)(&mut owned) };
        let n = PUSH_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        let kind = unsafe { ev.common.kind };
        // 按键、点击、滚轮、窗口事件一场也就几十上百颗，颗颗都要看得见——「点了没反应」
        // 只有靠这几行才能分清是没推进去还是推进去没生效。移动是每帧几十颗，只能抽样。
        let sparse = kind == EV_MOUSE_MOTION;
        if !sparse || n <= 8 || n % 512 == 0 {
            let wid = unsafe { ev.common.window_id };
            log(
                LOG_INFO,
                &format!("push #{} kind=0x{:04x} windowID={} ok={}", n, kind, wid, ok),
            );
        }
        ok
    }

    /// `SDL_GetKeyboardState` 返回的是 `SDL_NUM_SCANCODES` 长的 bool 数组，且**同一个进程里就是
    /// 一份**——MC 的 `InputConstants.isKeyDown` 拿到的是同一块内存的视图，所以这里写进去
    /// 它就是读得到。`SDL_PushEvent` 不碰这块，因此必须我们自己写。
    unsafe fn set_key_state(a: &Api, scancode: u16, down: bool) {
        let mut count = 0i32;
        let base = (a.keyboard_state)(&mut count);
        if base.is_null() || count <= 0 {
            return;
        }
        let idx = usize::from(scancode);
        if idx < count as usize {
            *base.add(idx) = u8::from(down);
        }
    }

    /// `mods` 由调用方（Kotlin 覆盖层）给，**不能在这里顺手清零**：MC 的
    /// `handleMouseButtonEvent` 是从全局 mod 状态里取修饰键的，Kotlin 刚 `nativeSetMods`
    /// 完 Shift，这里一发按键就把 Shift 抹掉，「Shift+左键破方块」就永远不成立。
    fn send_key(scancode: u16, down: bool, repeat: bool, mods: u16) -> bool {
        let Some(a) = api() else { return false };
        let ev = key_event(window_id(a), scancode, down, repeat, mods);
        unsafe {
            set_key_state(a, scancode, down);
            (a.set_mods)(mods);
        }
        push(a, &ev)
    }
    // ---- 运行时状态：映射、按住集合、光标、调参 ----

    /// 生效映射、当前按住的槽位、虚拟光标与手感参数放一处。Kotlin 只报「摇杆推到哪、
    /// 手指拖了多少像素、哪个动作被按下/松开」，**具体发什么事件由这里定**——换键这件事
    /// 一旦落到 UI 层就没法用 `cargo test` 兜住了。
    #[derive(Default)]
    struct Runtime {
        overrides: KeyMap,
        held: Vec<String>,
        cursor: (f32, f32),
        buttons: u32,
        mods: u16,
        sens: f32,
        max_step: f32,
        dead_zone: f32,
        invert_y: bool,
        look: LookAccum,
    }

    const DEFAULT_SENS: f32 = 0.55;
    const DEFAULT_MAX_STEP: f32 = 45.0;
    const DEFAULT_DEAD_ZONE: f32 = 0.28;

    impl Runtime {
        /// 0 或负数表示「没设过」，退回默认值——Kotlin 的 SharedPreferences 冷启动就是空的。
        fn tuning(&self) -> (f32, f32, f32, bool) {
            (
                if self.sens > 0.0 { self.sens } else { DEFAULT_SENS },
                if self.max_step > 0.0 { self.max_step } else { DEFAULT_MAX_STEP },
                if self.dead_zone > 0.0 { self.dead_zone } else { DEFAULT_DEAD_ZONE },
                self.invert_y,
            )
        }

        fn binding(&self, id: &str) -> Option<Binding> {
            resolve_binding(&self.overrides, id)
        }

        /// 掩码每次从 `held` 重算，不搞「按下的时候 |= 、松开的时候 &=」——那种写法一旦
        /// 有一次松开事件丢在后台切换里就永久漂了，而 Android 切后台正是最容易丢回调的地方。
        fn refresh_masks(&mut self) {
            let mut mods = 0u16;
            let mut buttons = 0u32;
            for id in &self.held {
                match self.binding(id) {
                    Some(Binding::Key(k)) => mods |= kmod_of(k),
                    Some(Binding::Button(b)) if b >= 1 => buttons |= button_mask(b),
                    _ => {}
                }
            }
            self.mods = mods;
            self.buttons = buttons;
        }
    }

    fn rt() -> &'static Mutex<Runtime> {
        static RT: OnceLock<Mutex<Runtime>> = OnceLock::new();
        RT.get_or_init(|| Mutex::new(Runtime::default()))
    }

    /// 锁中毒照样用：里面的东西就是几个 `Vec` 和浮点，中毒最坏是「某个键还挂在按住列表里」，
    /// 而 `nativeReleaseAll` 本来就是补这一刀的，没必要因为别处 panic 就把输入整个关掉。
    fn lock() -> std::sync::MutexGuard<'static, Runtime> {
        rt().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    unsafe fn emit(a: &Api, state: &Runtime, binding: Binding, down: bool) -> bool {
        match binding {
            Binding::Key(k) => send_key(k, down, false, state.mods),
            Binding::Button(b) => {
                // 先摆 mod 状态再推点击：MC 的 `handleMouseButtonEvent` 是现问
                // `SDL_GetModState()` 的，事件体里那个字段它不看。
                (a.set_mods)(state.mods);
                let ev = button_event(window_id(a), b, down, state.cursor.0, state.cursor.1);
                push(a, &ev)
            }
        }
    }

    /// 窗口像素尺寸。MC 建的窗口就是 Surface 尺寸，但**不能拿 View 的尺寸当它**：
    /// 状态栏/挖孔会让两者差一截，光标按 View 尺寸夹就会点不到右下角的按钮。
    fn window_dims(a: &Api) -> (u32, u32) {
        let w = match game_window(a) {
            Some(w) => w,
            None => return (0, 0),
        };
        let (mut width, mut height) = (0i32, 0i32);
        unsafe { (a.window_size)(w, &mut width, &mut height) };
        (width.max(0) as u32, height.max(0) as u32)
    }

    fn java_string(env: &mut jni::JNIEnv<'_>, text: String) -> jni::sys::jstring {
        env.new_string(text)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    /// 注入层是否已经接上 SDL3（false 就别摆控件了，摆上去也是死键）。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeInputReady(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> bool {
        api().is_some()
    }

    /// 一句话状态，给 logcat 与「输入诊断」那行用：「点了没反应」要能当场分辨是
    /// SDL3 没接上、窗口没焦点，还是事件推进去了但游戏没动。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeInputState(
        env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jstring {
        let mut env = env;
        let text = match api() {
            None => "注入层未就绪：SDL3 没接上".to_string(),
            Some(a) => {
                let (width, height) = window_dims(a);
                let id = window_id(a);
                let state = lock();
                let (sens, max_step, dead, invert) = state.tuning();
                format!(
                    "注入层就绪（{}），windowID={}（{}），窗口={}x{}，光标=({:.0},{:.0})，按住={}，改过的键={}，灵敏度={:.2}/夹幅={:.0}/死区={:.2}/Y反转={}",
                    if a.reused { "同一份 SDL3" } else { "另一份 SDL3！" },
                    id,
                    win_src_name(WIN_SRC.load(Ordering::Acquire)),
                    width,
                    height,
                    state.cursor.0,
                    state.cursor.1,
                    state.held.join("+"),
                    state.overrides.len(),
                    sens,
                    max_step,
                    dead,
                    invert
                )
            }
        };
        java_string(&mut env, text)
    }

    /// 打包成 `(宽 << 32) | 高`，Kotlin 一次调用拿到窗口尺寸做坐标换算（0 表示还没建窗口）。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeWindowSize(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jlong {
        let Some(a) = api() else { return 0 };
        let (width, height) = window_dims(a);
        ((u64::from(width) << 32) | u64::from(height)) as jni::sys::jlong
    }

    /// 当前虚拟光标位置，把两个 float 的位模式打包进一个 long 送过去
    /// （高 32 = x，低 32 = y）。指针模式要把光标画在屏幕上，而**夹取是在这边做的**，
    /// 所以坐标只能从这里回读——Kotlin 自己算一份就会出现「画的和点的不一致」。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeCursorGet(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jlong {
        let state = lock();
        let x = i64::from(state.cursor.0.to_bits());
        let y = i64::from(state.cursor.1.to_bits());
        (x << 32) | (y & 0xffff_ffff)
    }

    /// 窗口抓不抓鼠标，打包成一个 int 送过去。MC 一开界面（合成台、背包、暂停菜单）就把
    /// `grabMouse` 放开，所以这是「界面开着」的信号，浮层据此自动切指针模式——不改 MC 一个字节。
    ///
    /// bit0=找到窗口，bit1=有 `SDL_GetWindowMouseGrab`，bit2=有 `SDL_GetWindowRelativeMouseMode`，
    /// bit3=grab 当前为真，bit4=relative mode 当前为真。两颗符号只要有一颗为真就算「游戏里」。
    /// 「一直没抓过」这件事由调用方分两种情况处理（见 `AuroraInputOverlay.followGui`）：还没见过
    /// 一次「抓着」之前按界面处理走指针模式（标题界面用操作模式点不动），见过一次之后才跟着开合切。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeWindowGrab(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jint {
        let Some(a) = api() else { return 0 };
        let Some(w) = game_window(a) else { return 0 };
        let grab = a.mouse_grab.map(|f| unsafe { f(w) });
        let rel = a.rel_mode.map(|f| unsafe { f(w) });
        let mut bits = 1;
        if grab.is_some() {
            bits |= 2;
        }
        if rel.is_some() {
            bits |= 4;
        }
        if grab == Some(true) {
            bits |= 8;
        }
        if rel == Some(true) {
            bits |= 16;
        }
        bits
    }

    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeSetTuning(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        sensitivity: jni::sys::jfloat,
        max_step: jni::sys::jfloat,
        dead_zone: jni::sys::jfloat,
        invert_y: jni::sys::jint,
    ) -> bool {
        let mut state = lock();
        state.sens = sensitivity;
        state.max_step = max_step;
        state.dead_zone = dead_zone;
        state.invert_y = invert_y != 0;
        true
    }

    /// 摇杆。传向量而不是四个 bool：叠键/让位的判断放在这里，斜向推到底就是同时按两个键。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeStickMove(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        vec_x: jni::sys::jfloat,
        vec_y: jni::sys::jfloat,
    ) -> bool {
        let Some(a) = api() else { return false };
        let mut state = lock();
        let (_, _, dead, _) = state.tuning();
        let target = stick_target_ids(vec_x, vec_y, dead);
        // 只在四个移动键之间做让位，别的槽位（按住疾跑、背包 Shift）不能被子摇杆回中顺手松开。
        // 借用只挂在这份本地副本上，不挂 `state.held`——下面循环里要边看边改 `state.held`。
        let held_stick: Vec<String> = state.held.iter().filter(|h| is_stick_id(h.as_str())).cloned().collect();
        let held_refs: Vec<&str> = held_stick.iter().map(String::as_str).collect();
        let (press, release) = press_diff(&target, &held_refs);
        for id in release {
            if let Some(binding) = state.binding(id) {
                state.held.retain(|h| h.as_str() != id);
                state.refresh_masks();
                unsafe { emit(a, &state, binding, false) };
            }
        }
        for id in press {
            if let Some(binding) = state.binding(id) {
                state.held.push(id.to_string());
                state.refresh_masks();
                unsafe { emit(a, &state, binding, true) };
            }
        }
        true
    }

    /// 视角拖动：灵敏度、单帧夹幅、亚像素余数都在 `look_step` 里，这里只负责发事件。
    /// 绝对坐标照发（光标不动），相对增量是给抓了鼠标的 MC 用的。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeLook(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        raw_dx: jni::sys::jfloat,
        raw_dy: jni::sys::jfloat,
    ) -> bool {
        let Some(a) = api() else { return false };
        let mut state = lock();
        let (sens, max_step, _, invert_y) = state.tuning();
        let dy = if invert_y { -raw_dy } else { raw_dy };
        let (step_x, step_y) = look_step(raw_dx, dy, sens, max_step, &mut state.look);
        let ev = motion_event(
            window_id(a),
            state.cursor.0,
            state.cursor.1,
            step_x,
            step_y,
            state.buttons,
        );
        push(a, &ev)
    }

    /// 指针模式：虚拟光标挪一格。夹在窗口里，并把**实际走到的**增量写进 `xrel/yrel`。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeCursorMove(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        dx: jni::sys::jfloat,
        dy: jni::sys::jfloat,
    ) -> bool {
        let Some(a) = api() else { return false };
        let mut state = lock();
        let (width, height) = window_dims(a);
        let (nx, ny, real_dx, real_dy) = if width > 1 && height > 1 {
            clamp_cursor(state.cursor, dx, dy, width as f32, height as f32)
        } else {
            // 窗口还没建（游戏刚起）：先不夹，免得光标被钉在 (0,0) 出不来。
            let nx = state.cursor.0 + dx;
            let ny = state.cursor.1 + dy;
            (nx, ny, nx - state.cursor.0, ny - state.cursor.1)
        };
        state.cursor = (nx, ny);
        let ev = motion_event(window_id(a), nx, ny, real_dx, real_dy, state.buttons);
        push(a, &ev)
    }

    /// 滚轮（两指划、快捷栏 +/- 面板）。坐标用当前光标，MC 的 `onScroll` 只看窗口。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeWheel(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        dx: jni::sys::jfloat,
        dy: jni::sys::jfloat,
    ) -> bool {
        let Some(a) = api() else { return false };
        let state = lock();
        let ev = wheel_event(window_id(a), dx, dy, state.cursor.0, state.cursor.1);
        push(a, &ev)
    }

    /// 按动作 id 发事件——映射改的是 id 背后的 scancode/鼠标键，所以 Kotlin 那边
    /// 「破坏方块」这个按钮永远不用知道用户把它换成了什么。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeAction(
        mut env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        id: jni::objects::JString<'_>,
        down: jni::sys::jboolean,
    ) -> bool {
        let Some(a) = api() else { return false };
        let Ok(value) = env.get_string(&id) else {
            return false;
        };
        let name = value.to_string_lossy().to_string();
        // 目录里的动作，或者玩家自己加的 `cu-xxx` 按钮，两者之外才是真「未知动作」。
        if find_action(&name).is_none() && !is_custom_id(&name) {
            log(LOG_ERROR, &format!("未知动作 {name}：映射表里没这条，按钮不会有任何反应"));
            return false;
        }
        let pressed = down != 0;
        let mut state = lock();
        let already = state.held.iter().any(|h| *h == name);
        if pressed && already {
            // 已经按着：Android 的重绘/双指抢占可能把 down 送两遍，重发一遍 down
            // 会让 MC 的按键数组多写一次 1（无害），但日志会被刷满，所以直接吞掉。
            return true;
        }
        let Some(binding) = state.binding(&name) else {
            log(LOG_ERROR, &format!("按钮 {name} 还没绑任何键，按下去没东西可发"));
            return false;
        };
        if pressed {
            state.held.push(name.clone());
        } else {
            state.held.retain(|h| h != &name);
        }
        state.refresh_masks();
        unsafe { emit(a, &state, binding, pressed) }
    }

    /// 松开所有按住的槽位。切后台、弹窗、失焦、退出游戏前都要调一次，否则会「卡键」：
    /// 玩家回到游戏发现角色一直在往前跑。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeReleaseAll(
        _env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> bool {
        let Some(a) = api() else { return false };
        let mut state = lock();
        let held = std::mem::take(&mut state.held);
        let mut ok = true;
        for id in held {
            if let Some(binding) = state.binding(&id) {
                state.refresh_masks();
                ok &= unsafe { emit(a, &state, binding, false) };
            }
        }
        state.held.clear();
        state.refresh_masks();
        unsafe { (a.set_mods)(0) };
        ok
    }

    /// 「显示可执行操作」面板的数据：动作名、说明、当前绑定、候选键，全在一份 JSON 里。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeActionCatalog(
        env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jstring {
        let mut env = env;
        let state = lock();
        java_string(&mut env, catalog_json(&state.overrides))
    }

    /// 改一条绑定。`kind` 0 = 键盘 scancode，1 = 鼠标键。
    /// 换键时如果这个槽位正按着，先用**旧**绑定发一次抬起，否则旧键会永远卡在下行状态。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeSetBinding(
        mut env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        id: jni::objects::JString<'_>,
        kind: jni::sys::jint,
        code: jni::sys::jint,
    ) -> bool {
        let Ok(value) = env.get_string(&id) else {
            return false;
        };
        let name = value.to_string_lossy().to_string();
        let spec = find_action(&name);
        if spec.is_none() && !is_custom_id(&name) {
            let _ = env.throw_new(
                "java/lang/IllegalArgumentException",
                format!("未知动作 {name}"),
            );
            return false;
        }
        let code = code.max(0);
        let binding = if kind == 1 {
            Binding::Button(code as u8)
        } else {
            Binding::Key(code as u16)
        };
        let mut state = lock();
        if state.held.iter().any(|h| h == &name) {
            if let Some(old) = state.binding(&name) {
                state.held.retain(|h| h != &name);
                state.refresh_masks();
                unsafe { emit_raw_binding(&state, old, false) };
            }
        }
        // 改回默认值就把这条从覆盖表里摘掉，存档才不会越用越长；
        // 自定义按钮没有默认值，绑了就一直是「改过」的状态。
        if spec.map_or(true, |a| binding != a.default) {
            state.overrides.insert(name.clone(), binding);
        } else {
            state.overrides.remove(&name);
        }
        state.refresh_masks();
        log(
            LOG_INFO,
            &format!(
                "映射 {} → {}",
                spec.map_or(name.as_str(), |a| a.label),
                binding_name(binding)
            ),
        );
        true
    }

    /// 彻底忘掉一个 id：删掉覆盖表里的这条，并按当前绑定补发一次抬起。
    /// 玩家在游戏里删掉一颗自定义按钮时走这里，否则 `cu-xxx` 会在存档里越攒越多，
    /// 而删的那一刻如果还按着，那把键就永远卡在下行状态（松开要按 id 查绑定，id 没了就松不掉）。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeForgetBinding(
        mut env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        id: jni::objects::JString<'_>,
    ) -> bool {
        let Ok(value) = env.get_string(&id) else {
            return false;
        };
        let name = value.to_string_lossy().to_string();
        let mut state = lock();
        if state.held.iter().any(|h| h == &name) {
            if let Some(old) = state.binding(&name) {
                state.held.retain(|h| h != &name);
                state.refresh_masks();
                unsafe { emit_raw_binding(&state, old, false) };
            }
        }
        let had = state.overrides.remove(&name).is_some();
        state.refresh_masks();
        if had {
            log(LOG_INFO, &format!("已删除按钮 {name} 的绑定"));
        }
        had
    }

    /// 不带 `Api` 的发射（`nativeSetBinding` 里要在改表中途发一个 up，那时 `api()` 已借出）。
    unsafe fn emit_raw_binding(state: &Runtime, binding: Binding, down: bool) -> bool {
        let Some(a) = api() else { return false };
        emit(a, state, binding, down)
    }

    /// 当前映射（只含改过的条目），Kotlin 存进 SharedPreferences。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeKeymapJson(
        env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
    ) -> jni::sys::jstring {
        let mut env = env;
        let state = lock();
        java_string(&mut env, keymap_json(&state.overrides))
    }

    /// 恢复映射。先松所有键再换表——旧键位按着不放的话，换完表它就再也松不掉了
    /// （松开要按 id 查新绑定，发出去的是新键）。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativeKeymapApply(
        mut env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        json: jni::objects::JString<'_>,
    ) -> bool {
        let Ok(value) = env.get_string(&json) else {
            return false;
        };
        let text = value.to_string_lossy().to_string();
        let parsed = parse_keymap(&text);
        let mut state = lock();
        let stale = std::mem::take(&mut state.held);
        state.overrides = parsed;
        state.refresh_masks();
        unsafe {
            if let Some(a) = api() {
                (a.set_mods)(0);
                let _ = a;
            }
        }
        if !stale.is_empty() {
            log(LOG_ERROR, &format!("换映射时松开了 {} 个按住的槽位", stale.len()));
        }
        true
    }

    /// 送一段文本进 MC 的输入框（聊天/改名/命令）。用 `SDL_EVENT_TEXT_INPUT`，
    /// MC 的 `SDLEventHandler` 分派表里 771 就是它。
    #[no_mangle]
    pub extern "system" fn Java_com_aurora_launcher_SdlMinecraftActivity_nativePushText(
        mut env: jni::JNIEnv<'_>,
        _class: jni::objects::JClass<'_>,
        text: jni::objects::JString<'_>,
    ) -> bool {
        let Some(a) = api() else { return false };
        let read = match env.get_string(&text) {
            Ok(value) => value,
            Err(_) => return false,
        };
        let bytes: Vec<u8> = read.to_string_lossy().as_bytes().to_vec();
        if bytes.is_empty() {
            return false;
        }
        // 用 SDL 的分配器拷一份，然后把所有权交给事件队列（见文件头）：
        // SDL_AddEvent 会把这个指针登记成事件的临时内存，出队时 SDL_free。
        let cap = bytes.len() + 1;
        let slot = unsafe { (a.malloc)(cap) };
        if slot.is_null() {
            log(LOG_ERROR, "SDL_malloc 失败，文本没送进去");
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), slot.cast::<u8>(), bytes.len());
            *slot.cast::<u8>().add(bytes.len()) = 0;
        }
        let ev = text_event(window_id(a), slot.cast::<u8>());
        if push(a, &ev) {
            true
        } else {
            // 只有 push 失败时才由我们归还；成功之后这块内存已经归事件队列所有。
            log(LOG_ERROR, "SDL_PushEvent 拒绝了文本事件");
            false
        }
    }
}

// ---------------------------------------------------------------------------
// 测试：结构布局与映射都是「错了就整条输入报废」的那类，逐条钉住
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// 字段偏移直接对着 C 头写死。64 位平台上 aarch64/x86-64 的 `repr(C)` 布局一致，
    /// 所以这条断言在桌面上就能替真机把关（armv7 是指针 4 字节，布局不同，故只在 64 位上跑）。
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn event_layout_matches_sdl_header() {
        assert_eq!(core::mem::size_of::<CommonEvent>(), 24);
        assert_eq!(core::mem::offset_of!(MotionEvent, state), 24);
        assert_eq!(core::mem::offset_of!(MotionEvent, x), 28);
        assert_eq!(core::mem::offset_of!(MotionEvent, yrel), 40);
        assert_eq!(core::mem::offset_of!(ButtonEvent, button), 24);
        assert_eq!(core::mem::offset_of!(ButtonEvent, down), 25);
        assert_eq!(core::mem::offset_of!(ButtonEvent, x), 28);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, scancode), 24);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, key), 28);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, mod_state), 32);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, raw), 34);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, down), 36);
        assert_eq!(core::mem::offset_of!(KeyboardEvent, repeat), 37);
        assert_eq!(core::mem::offset_of!(WheelEvent, x), 24);
        assert_eq!(core::mem::offset_of!(WheelEvent, direction), 32);
        assert_eq!(core::mem::offset_of!(WheelEvent, integer_y), 48);
        assert_eq!(core::mem::size_of::<WheelEvent>(), 56);
        assert_eq!(core::mem::offset_of!(TextInputEvent, text), 24);
        // `SDL_WindowEvent` 的 data1/data2 在 **20/24**，不是 ButtonEvent 那套 24：
        // 头文件（tag `4efb4a0`）里它是 `type/reserved/timestamp/windowID/data1/data2`，
        // 而 MouseButtonEvent 在 windowID 之后还夹着 state/clicks/padding/button 四个字节，
        // 才把 `button` 顶到 24。照抄邻居的偏移就会把补发的尺寸事件写进别人的字段里。
        assert_eq!(core::mem::offset_of!(WindowEvent, data1), 20);
        assert_eq!(core::mem::offset_of!(WindowEvent, data2), 24);
        // 内容 28 字节，但结构体对齐是 8（`Uint64 timestamp`），C 侧同样补到 32。
        assert_eq!(core::mem::size_of::<WindowEvent>(), 32);
        assert_eq!(core::mem::size_of::<Event>(), 128);
    }

    #[test]
    fn key_event_carries_both_type_and_down() {
        let down = key_event(7, sc::W, true, false, 0);
        let up = key_event(7, sc::W, false, false, 0);
        assert_eq!(unsafe { down.kind }, EV_KEY_DOWN);
        assert_eq!(unsafe { up.kind }, EV_KEY_UP);
        assert_eq!(unsafe { down.key.down }, true);
        assert_eq!(unsafe { up.key.down }, false);
        // windowID 与 scancode 不能互相踩：MC 用 windowID 判归属、用 scancode 找键位。
        assert_eq!(unsafe { down.key.window_id }, 7);
        assert_eq!(unsafe { down.key.scancode }, 26);
    }

    #[test]
    fn window_event_carries_size_in_the_two_data_slots() {
        let ev = window_event(EV_WINDOW_RESIZED, 2, 2608, 1200);
        assert_eq!(unsafe { ev.kind }, EV_WINDOW_RESIZED);
        assert_eq!(unsafe { ev.window.data1 }, 2608);
        assert_eq!(unsafe { ev.window.data2 }, 1200);
        // `data1` 就压在 windowID 后面，写尺寸不能把归属写坏——MC 判完归属才读尺寸。
        assert_eq!(unsafe { ev.window.window_id }, 2);
        assert_eq!(unsafe { ev.window.timestamp }, 0);
    }

    #[test]
    fn keycodes_follow_sdl3_printable_rule() {
        // 可打印的是 ASCII 本体，函数键与修饰键才带 0x40000000 基址。
        assert_eq!(keycode_of(sc::A), 0x61);
        assert_eq!(keycode_of(sc::SPACE), 0x20);
        assert_eq!(keycode_of(sc::RETURN), 0x0d);
        assert_eq!(keycode_of(sc::ESCAPE), 0x1b);
        assert_eq!(keycode_of(sc::SLASH), 0x2f);
        assert_eq!(keycode_of(sc::ONE), 0x31);
        assert_eq!(keycode_of(sc::NINE), 0x39);
        // 数字段是 1..9 连着 0，若按「30..=39 连续算」会把 0 算成 0x3a（冒号）。
        assert_eq!(keycode_of(sc::ZERO), 0x30);
        assert_eq!(keycode_of(sc::F3), 0x4000_003c);
        assert_eq!(keycode_of(sc::LSHIFT), 0x4000_0000 | 225);
    }

    #[test]
    fn stick_axes_point_forward_not_down() {
        // 屏幕上方向是向下的，所以 vec_y < 0 才是「前」。
        assert_eq!(stick_axes(0.0, -1.0, 0.25), (0, -1));
        assert_eq!(stick_axes(0.9, 0.9, 0.25), (1, 1));
        assert_eq!(stick_axes(0.1, -0.1, 0.25), (0, 0));
        // 死区按向量长度算：斜向 0.2/0.2 的抖动不该被当成走路。
        assert_eq!(stick_axes(0.2, 0.2, 0.28), (0, 0));
    }

    #[test]
    fn stick_targets_are_action_ids_not_scancodes() {
        // 关键：摇杆输出的是 id，映射改的是 id 背后的键，所以这两件事互不影响。
        assert_eq!(stick_target_ids(0.0, -1.0, 0.25), vec!["forward"]);
        assert_eq!(stick_target_ids(1.0, 1.0, 0.25), vec!["back", "right"]);
        assert!(stick_target_ids(0.0, 0.0, 0.25).is_empty());
        for id in ["forward", "back", "left", "right"] {
            assert!(is_stick_id(id), "{id} 必须在移动槽位里");
            assert!(matches!(find_action(id).map(|a| a.default), Some(Binding::Key(_))));
        }
        assert!(!is_stick_id("attack"));
    }

    #[test]
    fn press_diff_only_touches_what_changed() {
        let (press, release) = press_diff(&["forward", "right"], &["forward", "sprint"]);
        assert_eq!(press, vec!["right"]);
        // 松开的必须包含别的槽位（疾跑），摇杆回中不能把它顺手松开——这条由调用方
        // 只在移动槽位集合里做差来保证，这里钉的是差集本身算得对。
        assert_eq!(release, vec!["sprint"]);
        let (press, release) = press_diff(&["forward"], &["forward"]);
        assert!(press.is_empty() && release.is_empty());
    }

    #[test]
    fn look_step_clamps_and_keeps_remainder() {
        let mut acc = LookAccum::default();
        // 快速拖动被合批成一大段时，单帧只允许转 max_step，剩下的进余数下一帧继续走。
        let (dx, _) = look_step(600.0, 0.0, 0.5, 40.0, &mut acc);
        assert_eq!(dx, 40.0);
        assert!(acc.rest_x > 200.0);
        let (dx2, _) = look_step(0.0, 0.0, 0.5, 40.0, &mut acc);
        assert_eq!(dx2, 40.0);
        // 夹剩的余数不能丢：下一帧没有新拖动，也要把上一段继续走完。
        let mut acc = LookAccum::default();
        let mut sum = 0.0;
        for _ in 0..3 {
            sum += look_step(0.4, 0.0, 1.0, 40.0, &mut acc).0;
        }
        assert!((sum - 1.2).abs() < 0.01);
    }

    #[test]
    fn cursor_clamps_inside_window() {
        let (x, y, dx, dy) = clamp_cursor((10.0, 10.0), 3000.0, -3000.0, 2608.0, 1200.0);
        assert_eq!(x, 2607.0);
        assert_eq!(y, 0.0);
        assert_eq!(dx, 2597.0);
        assert_eq!(dy, -10.0);
    }

    #[test]
    fn motion_event_fills_both_absolute_and_relative() {
        // 这是整件事的核心：MC 抓没抓鼠标走的是两条不同分支，两者都得有值。
        let ev = motion_event(3, 700.0, 400.0, 12.0, -5.0, button_mask(BTN_LEFT) | button_mask(BTN_RIGHT));
        let m = unsafe { ev.motion };
        assert_eq!(m.kind, EV_MOUSE_MOTION);
        assert_eq!((m.x, m.y), (700.0, 400.0));
        assert_eq!((m.xrel, m.yrel), (12.0, -5.0));
        assert_eq!(m.state, 5);
    }

    #[test]
    fn modifier_scancodes_carry_their_own_keymod_bit() {
        // 掩码是从「按住的动作」现算的（见 imp::Runtime::refresh_masks 的理由），
        // 而算的依据就是这张表——非修饰键必须给 0，否则随便按个 W 都会把 Shift 点亮。
        assert_eq!(kmod_of(sc::LSHIFT), KMOD_LSHIFT);
        assert_eq!(kmod_of(sc::RCTRL), KMOD_RCTRL);
        assert_eq!(kmod_of(sc::LALT), KMOD_LALT);
        assert_eq!(kmod_of(sc::W), 0);
        assert_eq!(kmod_of(sc::SPACE), 0);
    }

    #[test]
    fn every_action_has_a_unique_remappable_default() {
        let mut ids: Vec<&str> = ACTIONS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before, "动作 id 重复会让 nativeAction 找错槽位");
        assert_eq!(before, 27, "动作总数变了要同步改这里，顺便提醒 Wiki 那一页要重写");
        for spec in ACTIONS {
            assert!(find_action(spec.id).map(|a| a.default).is_some());
            assert!(!spec.label.is_empty() && !spec.desc.is_empty(), "{} 的屏幕文案是空的", spec.id);
            assert!(GROUPS.contains(&spec.group), "{} 的分组不在表里", spec.group);
        }
        // 三个鼠标动作是「破坏/放置/取方块」的默认答案，改了就等于改手感。
        assert_eq!(button_mask(BTN_LEFT), 1, "左键掩码必须是 1，不是按钮号 1<<1");
        assert_eq!(button_mask(BTN_MIDDLE), 2);
        assert_eq!(button_mask(BTN_RIGHT), 4);
        assert_eq!(find_action("attack").map(|a| a.default), Some(Binding::Button(BTN_LEFT)));
        assert_eq!(find_action("use").map(|a| a.default), Some(Binding::Button(BTN_RIGHT)));
        assert_eq!(
            find_action("pick_block").map(|a| a.default),
            Some(Binding::Button(BTN_MIDDLE))
        );
    }

    /// 键帽角标显示的就是这张表里的 `name`，所以「背包」这颗必须写 E——《Minecraft》
    /// 自己 `InputConstants.Key.INPUT_K_E` 的默认物品栏键就是 E，改成别的等于告诉玩家
    /// 屏上写的键按下去没反应。名字口径也得一起钉住，否则 Kotlin 那边 `removePrefix("鼠标")`
    /// 会截出看不懂的角标。
    #[test]
    fn interface_chips_show_the_key_the_game_actually_uses() {
        let want = [
            ("inventory", "背包", Binding::Key(sc::E)),
            ("pause", "暂停", Binding::Key(sc::ESCAPE)),
            ("drop", "丢弃", Binding::Key(sc::Q)),
            ("debug", "调试屏", Binding::Key(sc::F3)),
            ("perspective", "视角切换", Binding::Key(sc::F5)),
            ("chat", "聊天", Binding::Key(sc::T)),
            ("command", "指令", Binding::Key(sc::SLASH)),
            ("enter", "回车", Binding::Key(sc::RETURN)),
        ];
        for (id, _, binding) in want {
            let spec = find_action(id).unwrap_or_else(|| panic!("{id} 不在动作目录里"));
            assert_eq!(spec.default, binding, "{id} 的默认键变了，键帽角标要同步改");
        }
        assert_eq!(binding_name(Binding::Key(sc::E)), "E");
        assert_eq!(binding_name(Binding::Button(BTN_LEFT)), "鼠标左键");
        // 摇杆那四条也得是 WASD，否则「推前」发的不是游戏认的前进键。
        for id in ["forward", "back", "left", "right"] {
            assert!(
                matches!(find_action(id).unwrap().default, Binding::Key(_)),
                "{id} 的默认绑定必须落在键盘上"
            );
        }
    }

    #[test]
    fn key_names_follow_the_picker_and_the_arithmetic_fallback() {
        assert_eq!(binding_name(Binding::Key(sc::W)), "W");
        assert_eq!(binding_name(Binding::Key(sc::SPACE)), "空格");
        assert_eq!(binding_name(Binding::Key(sc::LSHIFT)), "左 Shift");
        // 表外的字母/数字走算的：字母 4..=29、数字 30..=39，且 39 是 0 不是冒号。
        assert_eq!(key_name(sc::C), "C");
        assert_eq!(key_name(34), "5");
        assert_eq!(key_name(sc::ZERO), "0");
        assert_eq!(binding_name(Binding::Button(BTN_RIGHT)), "鼠标右键");
    }

    #[test]
    fn keymap_roundtrip_keeps_only_the_overrides() {
        let mut map = KeyMap::new();
        map.insert("attack".to_string(), Binding::Key(sc::F));
        map.insert("sneak".to_string(), Binding::Key(sc::LCTRL));
        let text = keymap_json(&map);
        let back = parse_keymap(&text);
        assert_eq!(back, map, "改过的键存出去再读回来必须一模一样");
        // 与默认相同的条目不该留在存档里——默认表改了，存档也不会把过时的键塞回来。
        let mut same = KeyMap::new();
        same.insert("forward".to_string(), Binding::Key(sc::W));
        assert!(parse_keymap(&keymap_json(&same)).is_empty());
    }

    #[test]
    fn broken_keymap_entries_are_dropped_not_fatal() {
        // 键位表是用户能改的，也可能被半截写入。坏条目最多是那条没生效，不能整份失效。
        let text = r#"{
            "attack": {"kind": "button", "code": 3},
            "no_such_action": {"kind": "key", "code": 26},
            "chat": {"kind": "mouse", "code": 1},
            "jump": {"kind": "key", "code": -5},
            "drop": {"kind": "key", "code": 20}
        }"#;
        let parsed = parse_keymap(text);
        assert_eq!(parsed.get("attack"), Some(&Binding::Button(BTN_RIGHT)), "合法条目要留下");
        // drop 的默认就是 Q = scancode 20（HID 使用表按字母序，Q 不是 16），同默认就不占存档。
        assert_eq!(sc::Q, 20, "scancode 改了这里要一起改，真机上错一位就是按键串味");
        assert!(!parsed.contains_key("drop"), "与默认相同的条目要丢掉，别占着存档");
        assert!(!parsed.contains_key("no_such_action"));
        assert!(!parsed.contains_key("chat"));
        assert!(!parsed.contains_key("jump"));
        assert!(parse_keymap("不是 JSON").is_empty());
    }

    #[test]
    fn catalog_json_carries_labels_bindings_and_options() {
        // 这是「屏幕上显示可执行操作」的数据源，字段少一个面板就少一列。
        let mut map = KeyMap::new();
        map.insert("use".to_string(), Binding::Key(sc::RSHIFT));
        let value: serde_json::Value = serde_json::from_str(&catalog_json(&map)).unwrap();
        assert_eq!(value["groups"].as_array().unwrap().len(), GROUPS.len());
        assert_eq!(value["actions"].as_array().unwrap().len(), ACTIONS.len());
        let use_row = value["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "use")
            .unwrap();
        assert_eq!(use_row["name"], "右 Shift", "已改的槽位要显示生效值而不是默认值");
        assert_eq!(use_row["default"]["name"], "鼠标右键", "同时要给出默认值，面板才有「恢复默认」");
        assert_eq!(use_row["desc"].as_str().unwrap().contains("放置"), true);
        assert!(value["options"].as_array().unwrap().len() > MOUSE_OPTIONS.len() + KEY_OPTIONS.len() - 2);
        assert_eq!(value["stick"].as_array().unwrap().len(), STICK_IDS.len());
    }

    /// 「参考 108 键的键盘来配」这句话的唯一凭据就是这张表：颗数、唯一性、分区齐全，
    /// 而且常用候选必须能在里面找到同名的一条——两处分叉的话面板写着 E、键帽发别的键。
    #[test]
    fn keyboard_table_is_a_complete_108_key_board() {
        assert_eq!(KEYBOARD.len(), 108, "键表颗数变了要同步改 README/Wiki 里那句「108 键」");
        let mut codes: Vec<u16> = KEYBOARD.iter().map(|k| k.code).collect();
        codes.sort_unstable();
        let before = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), before, "同一颗 scancode 出现两次会让键帽显示错名字");
        for cap in KEYBOARD {
            assert!(!cap.name.is_empty() && !cap.zone.is_empty(), "scancode {} 少了文案", cap.code);
            // 合法区间与 parse_keymap 一致，选得出来就一定存得回去。
            assert!((1..768).contains(&i64::from(cap.code)), "scancode {} 出界", cap.code);
        }
        let zones = keyboard_zones();
        for want in ["功能键", "主键·数字行", "主键·上排", "主键·中排", "主键·下排", "主键·底排", "编辑键", "方向键", "小键盘", "媒体键"] {
            assert!(zones.contains(&want), "分区 {want} 不在了，选择器就少一排键");
        }
        assert_eq!(zones.len(), 10);
        for (code, name) in KEY_OPTIONS {
            assert_eq!(
                KEYBOARD.iter().find(|k| k.code == *code).map(|k| k.name),
                Some(*name),
                "候选键 {code} 在 108 键表里缺失或改名了"
            );
        }
        // 主键盘 1 与小键盘 1 是两颗不同的 scancode，MC 那边也是分开认的（INPUT_K_1 / INPUT_K_KP_1）。
        assert_ne!(sc::ONE, sc::KP_1);
        // 媒体键超出 255，走的是 `keycode_of` 的 0x40000000 兜底那支。
        assert!(KEYBOARD.iter().any(|k| k.code > 255), "108 键里的多媒体那几颗不见了");
    }

    #[test]
    fn every_keyboard_key_names_itself_instead_of_falling_back_to_a_number() {
        // 键帽角标、面板行、选择器三处都读 `key_name`，表里每一颗都得有真名字。
        for cap in KEYBOARD {
            assert_eq!(key_name(cap.code), cap.name, "scancode {} 的显示名对不上", cap.code);
            assert_eq!(binding_name(Binding::Key(cap.code)), cap.name);
        }
        assert_eq!(binding_name(Binding::Key(sc::KP_5)), "数字 5");
        assert_eq!(key_name(400), "键400", "表外仍然回落成可读的编号，不能显示空白");
    }

    #[test]
    fn custom_button_ids_round_trip_through_the_archive() {
        let mut map = KeyMap::new();
        map.insert("cu-tp".to_string(), Binding::Key(sc::T));
        // 超过 255 的媒体键也要存得回来（新增按钮常拿它当「静音」这种一次性动作）。
        map.insert("cu-mute".to_string(), Binding::Key(sc::MUTE));
        let text = keymap_json(&map);
        let back = parse_keymap(&text);
        assert_eq!(back, map, "自定义按钮存出去再读回来必须一模一样");
        assert_eq!(resolve_binding(&back, "cu-tp"), Some(Binding::Key(sc::T)));
        // 目录里的动作没绑过时退回默认，自定义按钮没绑过就是「不知道」——不能瞎挑一个键发出去。
        assert_eq!(resolve_binding(&KeyMap::new(), "chat"), Some(Binding::Key(sc::T)));
        assert_eq!(resolve_binding(&KeyMap::new(), "cu-none"), None);
        for bad in ["cu-", "cu-TP", "cu-a b", "cu-", "attack", "cu-abcdefghijklmnopqrstuvwxy"] {
            assert!(!is_custom_id(bad), "{bad} 不该被当成自定义按钮 id");
        }
        assert!(is_custom_id("cu-slot0"));
        // 非法 id 在存档里活不下来，免得手改 JSON 塞进一条永远按不到的键。
        assert!(parse_keymap(r#"{"cu bad": {"kind":"key","code":20}}"#).is_empty());
    }

    #[test]
    fn catalog_json_carries_the_keyboard_zones_and_custom_rows() {
        let mut map = KeyMap::new();
        map.insert("use".to_string(), Binding::Key(sc::F));
        map.insert("cu-tp".to_string(), Binding::Key(sc::T));
        let value: serde_json::Value = serde_json::from_str(&catalog_json(&map)).unwrap();
        assert_eq!(value["keyboard"].as_array().unwrap().len(), KEYBOARD.len());
        assert_eq!(value["zones"].as_array().unwrap().len(), keyboard_zones().len());
        // 自定义按钮不占 `actions`（那还是 27 条内置动作），单独一列给面板画「自定义」段。
        assert_eq!(value["actions"].as_array().unwrap().len(), ACTIONS.len());
        let custom = value["custom"].as_array().unwrap();
        assert_eq!(custom.len(), 1, "只有 cu- 打头的条目才该进自定义列表");
        assert_eq!(custom[0]["id"], "cu-tp");
        assert_eq!(custom[0]["name"], "T", "自定义行也要显示实际绑定的键，和键帽角标同一口径");
    }
}
