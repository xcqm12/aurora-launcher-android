package com.aurora.launcher

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.SharedPreferences
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PointF
import android.graphics.RectF
import android.text.InputType
import android.util.Log
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.sqrt

/**
 * 安卓端的屏上操作层：虚拟摇杆、鼠标指针、可自定义的键盘/鼠标映射，外加一份列在屏幕上的
 * 「可执行操作」面板。
 *
 * 它盖在 SDL 的 `SDLSurface` 之上（同一个 `mLayout` 里的兄弟 View），**不改 vendor 的
 * `org.libsdl.app` 那 12 个文件**：上游 `SDLActivity` 已经把 `mLayout` 开成
 * `protected static ViewGroup`（SDLActivity.java:218 声明、:460 建、:486 `setContentView`），
 * 加一个自己的 View 就够了。之所以画得到游戏上面：MC 26.4 的窗口后端是 `lwjgl-sdl`，
 * SurfaceView 默认在窗口层之下，后加的同级 View 自然压在画面上。
 *
 * 为什么要自己写一层、而不是等 SDL 认触屏：`SDLEventHandler.pollEvents()` 的分派表里只有
 * 键盘（768/769）、文本（770/771）、鼠标（1024..1027）与丢文件（4096..4099），
 * **一条 `SDL_EVENT_FINGER_*` 都不读**——手指点屏幕对 MC 来说就是什么都没发生。所以这里把触屏
 * 折算成鼠标 + 键盘喂回 MC 本来就在听的通道。折算规则、动作目录、映射与手感参数全在
 * `android_input.rs`（纯逻辑，`cargo test` 钉得住），本文件只管几何、绘制与控件。
 *
 * 两种模式各解决一半问题：
 * - 指针模式：菜单、背包这类**要绝对坐标**的界面。拖动 = 移光标，单击 = 左键，另有左/中/右
 *   三颗专用键，双指上下滑 = 滚轮。
 * - 操作模式：进了世界之后。左摇杆走路（走路/奔跑/游泳共用），右侧空白拖动转视角，
 *   破坏/放置/跳跃/潜行/疾跑/飞行在右手拇指区，快捷栏与界面键沿边排。
 *
 * 开合成台／背包／菜单时自动切到指针模式、关掉自动切回操作模式，判据是 SDL 窗口的抓鼠标状态
 * （见 `followGui`）；还没见过这台设备抓鼠标之前先给指针模式，否则标题界面的「单人游戏」点不动。
 * 顶排那颗角标仍然能手动切，手动切只让位这一次开合，下一次交还自动。
 *
 * 「哪个槽位发哪个键」由 Rust 的动作目录给出，面板里当场能改、能存、能恢复默认——发事件时
 * 是按 id 现查绑定的，所以改完立刻生效，不需要重启游戏。
 */
class AuroraInputOverlay(private val owner: Activity) : View(owner) {

  enum class Mode { POINTER, PLAY }

  private val prefs: SharedPreferences = owner.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
  private var mode = if (prefs.getString(KEY_MODE, null) == Mode.POINTER.name) Mode.POINTER else Mode.PLAY

  /**
   * 这台设备的 MC 到底有没有用「抓鼠标」表示界面开合——见过一次「抓着」才算承认这个信号。
   * 没承认之前一律按「界面开着」给指针模式：标题界面与主菜单本来就不抓，而操作模式点不动菜单按钮；
   * 真进了世界看到一次抓鼠标就切回操作模式，之后再按开合跟随。
   * 万一某台设备的 MC 从头到尾都不碰 grab，代价是停在指针模式，玩家手动切「操作」后也不会被抢回去
   * （没有开合就没有切换），比停在操作模式点不动菜单要轻。
   */
  private var grabUsable = false

  /** 上一次读到的界面状态，只用来认「变了没有」。 */
  private var guiOpen = false

  /** 校准完成之前先按指针模式起步，只提示一次，别每半秒刷一条。 */
  private var bootPointerDone = false

  /** 玩家手动切过模式之后就不再自动跟，直到下一次界面开合把控制权还回来。 */
  private var autoFollowGui = true

  /** 读不到 native 符号时只报一次，别每半秒刷一条日志。 */
  private var grabBroken = false

  /** 整层可见性：隐藏后触摸必须原样交给 SDL，不然游戏里点不动任何东西。 */
  private var shown = prefs.getBoolean(KEY_SHOWN, true)

  private var uiScale = prefs.getFloat(KEY_SCALE, 1.0f)
  private var sensitivity = prefs.getFloat(KEY_SENS, 0f)
  private var maxStep = prefs.getFloat(KEY_MAX_STEP, 0f)
  private var deadZone = prefs.getFloat(KEY_DEAD_ZONE, 0f)
  private var invertY = prefs.getBoolean(KEY_INVERT_Y, false)

  private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
  private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    style = Paint.Style.STROKE
    strokeWidth = 2f
  }
  private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    textAlign = Paint.Align.CENTER
    color = Color.WHITE
  }
  /** 键帽角标：写这颗实际发的键。`Align.RIGHT` 才能贴着右上角排而不溢出。 */
  private val hint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    color = Color.argb(225, 255, 235, 150)
    textAlign = Paint.Align.RIGHT
  }

  /**
   * 一颗屏上按钮。`id` 就是动作目录里的 id，所以按钮和面板说的永远是同一套名字。
   * `bind` 是这颗现在**实际发出去**的键（背包 → E），从注入层的动作目录读，所以玩家把
   * 背包改成 Tab 之后屏上这颗跟着变，不会写着 E 发着别的。
   */
  private class Slot(val id: String, val text: String, val rect: RectF, val bind: String?)

  /** 动作 id → 当前绑定的显示名。目录读不到时是空的，屏上只写中文名，不瞎猜一个键。 */
  private val bindNames = HashMap<String, String>()

  private val slots = mutableListOf<Slot>()
  private var stickCx = 0f
  private var stickCy = 0f
  private var stickR = 0f
  private val panelRect = RectF()
  private val modeRect = RectF()
  private val hideRect = RectF()
  private val restoreRect = RectF()

  /** 触点归属：谁在按哪颗键、谁是摇杆、谁是视角、谁在拖光标、谁在滚。 */
  private val pressing = HashMap<Int, String>()
  private var stickId = INVALID
  private var lookId = INVALID
  private var dragId = INVALID
  private var wheelId = INVALID
  private val stickVec = PointF()
  private var lastLookX = 0f
  private var lastLookY = 0f
  private var lastDragX = 0f
  private var lastDragY = 0f
  private var dragMoved = false
  private var wheelAcc = 0f
  private var cursorX = 0f
  private var cursorY = 0f

  /**
   * 系统栏与挖孔压下来的那圈不能摸的地方（屏像素）。test22 量到的第一个硬缺陷就在这：
   * 顶排角标原本从 y=16 起画，而状态栏占掉上面 144 px，`dumpsys window` 里
   * `Window{… u0 StatusBar}` 是我们的上层窗口——手指落在状态栏上的触摸根本到不了本 View，
   * 于是「隐藏」点不动、模式切不了，收起之后连「唤出」都摸不到。
   */
  private var insetL = 0f
  private var insetT = 0f
  private var insetR = 0f
  private var insetB = 0f

  // layout() 每次按 insets 重算，place() 与 onDraw 都读这四个值。
  private var safeL = 0f
  private var safeT = 0f
  private var safeR = 0f
  private var safeB = 0f

  /** 底部接口行的左边界与上边界，提示语要给它让位（不然两行字叠在一起）。 */
  private var bottomRowLeft = 0f
  private var bottomRowTop = 0f

  /**
   * View 像素 → 窗口像素。SDL 建的窗口就是 Surface 尺寸，但状态栏/挖孔会让两者差一截，
   * 差一点就是「点右下角却点中别处」，所以按 `nativeWindowSize()` 的实测值换算。
   */
  private var scaleX = 1f
  private var scaleY = 1f

  private var ready = false
  private var panelDialog: AlertDialog? = null
  private var lastStateLine: String = ""

  init {
    isFocusable = false
    isClickable = true
    setBackgroundColor(Color.TRANSPARENT)
    // 盖在 SDLSurface 上面；SDL 自己的隐藏输入框也在同一个 parent 里，不抢触摸。
    elevation = 24f
    // insets 一变就重排；把 insets 原样返回，别把它吃掉——SDLSurface 也要这份。
    setOnApplyWindowInsetsListener { _, insets ->
      if (readInsets()) relayout()
      insets
    }
  }

  // -------------------------------------------------------------------------
  // 与注入层接头
  // -------------------------------------------------------------------------

  /**
   * `libaurora_launcher_lib.so` 是 SDL 在它自己的线程里按 `getLibraries()` 顺序装上的，
   * 比 `onCreate` 晚，所以这里探测而不是直接调——直接调会在符号还没就位时抛
   * `UnsatisfiedLinkError`。探不上就退回「没有屏上控件」的原样行为，绝不拦住建页面。
   */
  fun attach() {
    probe(0)
  }

  private fun probe(attempt: Int) {
    val alive = try {
      SdlMinecraftActivity.nativeInputReady()
    } catch (t: Throwable) {
      Log.v(TAG, "注入层还没就位（第 $attempt 次）：${t.javaClass.simpleName}")
      false
    }
    if (alive) {
      ready = true
      restoreKeymap()
      applyTuning()
      syncCursor(true)
      lastStateLine = SdlMinecraftActivity.nativeInputState() ?: "注入层未就绪"
      Log.i(TAG, lastStateLine)
      // 收起状态**不能**设成 GONE：GONE 的 View 收不到触摸，那颗「唤出」角标就永远点不到了。
      visibility = VISIBLE
      invalidate()
      // attach 那一刻游戏窗口往往还没建，读到的 windowID=0 是**旧值**，拿它下结论会把
      // 「注入没通」和「读得太早」混成一件事。挂个慢速刷新，屏上那行始终是现在的状态。
      removeCallbacks(stateTicker)
      postDelayed(stateTicker, STATE_MS)
      return
    }
    if (attempt < PROBE_TRIES) {
      postDelayed({ probe(attempt + 1) }, PROBE_MS)
    } else {
      Log.e(TAG, "注入层始终没接上 SDL3，屏上按键不会有反应")
      ready = false
      visibility = GONE
    }
  }

  private fun applyTuning() {
    if (ready) SdlMinecraftActivity.nativeSetTuning(sensitivity, maxStep, deadZone, if (invertY) 1 else 0)
  }

  /** 半秒一次的只读刷新；文本没变就不重绘，免得在屏幕上一闪一闪。 */
  private val stateTicker = object : Runnable {
    override fun run() {
      if (!ready) return
      followGui()
      val line = try {
        SdlMinecraftActivity.nativeInputState()
      } catch (t: Throwable) {
        null
      }
      if (line != null && line != lastStateLine) {
        lastStateLine = line
        Log.i(TAG, line)
        invalidate()
      }
      postDelayed(this, STATE_MS)
    }
  }

  /**
   * 界面一开就切到指针模式，一关就切回操作模式。判据是 SDL 窗口的抓鼠标状态：MC 的
   * `MouseHandler.grabMouse` 在开合成台／背包／菜单时被放开，`SDL_SetWindowMouseGrab` 与
   * `SDL_GetWindowRelativeMouseMode` 一起变假——这是不碰 MC 一个字节就能知道「界面开着」的
   * 唯一引擎级信号，而指针模式要的就是这批绝对坐标界面。
   *
   * 见 [grabUsable]：没亲眼见过一次「抓着」之前按「界面开着」处理（菜单点得动要紧），
   * 见到第一次就切回操作模式，之后才跟着开合走。
   */
  private fun followGui() {
    if (grabBroken) return
    val bits = try {
      SdlMinecraftActivity.nativeWindowGrab()
    } catch (t: Throwable) {
      grabBroken = true
      Log.w(TAG, "读不到窗口抓鼠标状态，界面自动切指针不做了：${t.javaClass.simpleName}")
      return
    }
    // 窗口还没建（启动器界面、游戏没起）时整份是 0，那不是「界面开着」。
    if (bits and BIT_WIN == 0) return
    // 窗口没焦点时这个信号不作数：弹通知、下拉状态栏都会让 MC 暂时放开相对模式，
    // 那不是玩家开了界面。真机实测过一发——`15:21:37.701 FocusPlugin onNotificationPosted`
    // 之后 1ms 就打出 `界面开（抓鼠标位=0x7）`，摇杆白闪一秒。等焦点回来再判。
    if (!hasWindowFocus()) return
    val grabbed = bits and (BIT_GRAB or BIT_REL) != 0
    if (!grabUsable) {
      // 校准还没完成：这台设备到底用不用「抓鼠标」表示界面开合，只有亲眼见过一次「抓着」才知道。
      if (grabbed) {
        grabUsable = true
        guiOpen = false
        Log.i(TAG, "第一次看到窗口抓鼠标（位=0x${bits.toString(16)}），界面自动切指针开始生效")
        if (autoFollowGui) applyMode(Mode.PLAY)
      } else if (!bootPointerDone) {
        // 标题界面与主菜单本来就不抓鼠标，而操作模式下单击发的是 attack／使用（见 `onTouchEvent`
        // 的 `lookId` 分支），光标还停在 (0,0)——于是「单人游戏」一颗都点不动。校准完成之前一律
        // 当界面开着处理，菜单先点得动；进了世界看到抓鼠标自然切回操作模式。
        bootPointerDone = true
        Log.i(TAG, "还没见过这台设备抓鼠标，先切指针模式让菜单点得动（位=0x${bits.toString(16)}）")
        if (autoFollowGui) applyMode(Mode.POINTER)
      }
      return
    }
    val open = !grabbed
    if (open == guiOpen) return
    guiOpen = open
    Log.i(TAG, "界面${if (open) "开" else "关"}（抓鼠标位=0x${bits.toString(16)}，可用=$grabUsable，跟随=${if (autoFollowGui) "自动" else "手动"}）")
    if (!autoFollowGui) {
      // 手动切过就让他这次说了算，别抢；下一次开合再交还自动，否则玩家退出背包时会被留在指针模式。
      autoFollowGui = true
      return
    }
    applyMode(if (open) Mode.POINTER else Mode.PLAY)
  }

  /** 切模式并落盘。松键 + 重排是原来手动切那颗角标就走的两步，自动切必须一模一样。 */
  private fun applyMode(next: Mode) {
    if (mode == next) return
    mode = next
    prefs.edit().putString(KEY_MODE, next.name).apply()
    releaseAll()
    relayout()
    invalidate()
  }

  override fun onDetachedFromWindow() {
    removeCallbacks(stateTicker)
    super.onDetachedFromWindow()
  }

  /** 冷启动把存好的映射推回注入层。坏 JSON 在 Rust 侧逐条丢弃，这里不用防。 */
  private fun restoreKeymap() {
    if (!ready) return
    prefs.getString(KEY_KEYMAP, null)?.let { SdlMinecraftActivity.nativeKeymapApply(it) }
    refreshBindNames()
  }

  /**
   * 从注入层读每条动作**当前**绑定，供键帽角标用。目录是那份 JSON 的唯一作者（Rust
   * `catalog_json`），所以这里只做显示层的缩写：`鼠标左键` 截成 `左键`，芯片只有那么宽。
   */
  private fun refreshBindNames() {
    val json = try {
      SdlMinecraftActivity.nativeActionCatalog()
    } catch (t: Throwable) {
      null
    } ?: return
    try {
      val actions = JSONObject(json).getJSONArray("actions")
      for (i in 0 until actions.length()) {
        val a = actions.getJSONObject(i)
        bindNames[a.getString("id")] = a.getString("name").removePrefix("鼠标")
      }
    } catch (t: Throwable) {
      Log.w(TAG, "读动作目录失败，键帽不显示键名：${t.javaClass.simpleName}")
      return
    }
    if (width > 0) layout(width.toFloat(), height.toFloat())
    invalidate()
  }

  /**
   * 光标位置回读。夹取是在 Rust 做的（`clamp_cursor`），画的必须是同一份，否则会出现
   * 「准星在 A、点下去是 B」。`size` 为真时顺带重算像素比例。
   */
  private fun syncCursor(size: Boolean) {
    if (!ready) return
    val packed = SdlMinecraftActivity.nativeCursorGet()
    cursorX = Float.fromBits((packed ushr 32).toInt())
    cursorY = Float.fromBits((packed and 0xffff_ffffL).toInt())
    if (!size) return
    val bits = SdlMinecraftActivity.nativeWindowSize()
    val w = ((bits ushr 32) and 0xffff_ffffL).toInt()
    val h = (bits and 0xffff_ffffL).toInt()
    if (w > 0 && h > 0 && width > 0 && height > 0) {
      scaleX = w.toFloat() / width.toFloat()
      scaleY = h.toFloat() / height.toFloat()
    }
  }

  /** 切后台、弹窗、失焦都要调，否则回来就是「角色一直在往前跑」。 */
  fun releaseAll() {
    pressing.clear()
    stickId = INVALID
    lookId = INVALID
    dragId = INVALID
    wheelId = INVALID
    stickVec.set(0f, 0f)
    if (ready) SdlMinecraftActivity.nativeReleaseAll()
  }

  // -------------------------------------------------------------------------
  // 布局
  // -------------------------------------------------------------------------

  override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
    super.onSizeChanged(w, h, oldw, oldh)
    readInsets()
    layout(w.toFloat(), h.toFloat())
    syncCursor(true)
  }

  /**
   * 读系统栏 + 挖孔压掉的边。`rootWindowInsets` 在 attach 之前是 null，所以两条路都留：
   * 拿得到就用它（API 23+，本包 minSdk 24），拿不到就退回 `getWindowVisibleDisplayFrame`——
   * 后者给的是「可见帧」，状态栏/导航条都已经扣掉了，缺的只是挖孔。
   */
  private fun readInsets(): Boolean {
    var l = 0f
    var t = 0f
    var r = 0f
    var b = 0f
    val ri = if (android.os.Build.VERSION.SDK_INT >= 23) rootView?.rootWindowInsets else null
    if (ri != null) {
      l = ri.systemWindowInsetLeft.toFloat()
      t = ri.systemWindowInsetTop.toFloat()
      r = ri.systemWindowInsetRight.toFloat()
      b = ri.systemWindowInsetBottom.toFloat()
      if (android.os.Build.VERSION.SDK_INT >= 28) {
        ri.displayCutout?.let { c ->
          l = maxOf(l, c.safeInsetLeft.toFloat())
          t = maxOf(t, c.safeInsetTop.toFloat())
          r = maxOf(r, c.safeInsetRight.toFloat())
          b = maxOf(b, c.safeInsetBottom.toFloat())
        }
      }
    } else if (width > 0 && height > 0) {
      val vis = android.graphics.Rect()
      getWindowVisibleDisplayFrame(vis)
      if (vis.width() > 0 && vis.height() > 0) {
        l = vis.left.toFloat()
        t = vis.top.toFloat()
        r = (width - vis.right).toFloat().coerceAtLeast(0f)
        b = (height - vis.bottom).toFloat().coerceAtLeast(0f)
      }
    }
    // 荒谬值当没有：整屏都被吃掉时（悬浮窗、分屏）宁可贴边画，也不要画到看不见的地方。
    if (l + r >= width * 0.6f || t + b >= height * 0.6f) {
      l = 0f
      t = 0f
      r = 0f
      b = 0f
    }
    if (l == insetL && t == insetT && r == insetR && b == insetB) return false
    insetL = l
    insetT = t
    insetR = r
    insetB = b
    return true
  }

  private fun relayout() {
    if (width > 0 && height > 0) {
      readInsets()
      layout(width.toFloat(), height.toFloat())
      invalidate()
    }
  }

  private fun layout(w: Float, h: Float) {
    slots.clear()
    val s = uiScale
    val unit = minOf(w, h)
    label.textSize = 0.030f * unit * s
    hint.textSize = 0.018f * unit * s
    val gap = 0.006f * w
    val chipW = 0.060f * w * s
    val chipH = 0.070f * h * s
    val left = insetL
    val top = insetT
    val right = w - insetR
    val bottom = h - insetB
    safeL = left
    safeT = top
    safeR = right
    safeB = bottom

    // 右上角三颗固定：面板、模式、隐藏。隐藏必须留一颗能再叫出来的地方（见 makeVisible）。
    rectTo(hideRect, right - chipW - gap, top + gap, chipW, chipH)
    rectTo(modeRect, hideRect.left - chipW - gap, top + gap, chipW, chipH)
    rectTo(panelRect, modeRect.left - chipW - gap, top + gap, chipW, chipH)
    // 收起之后只剩这颗角标，位置与「隐藏」重合，摸得熟。
    rectTo(restoreRect, right - 0.062f * w * s - gap, top + gap, 0.062f * w * s, 0.062f * h * s)

    val iw = 0.044f * w * s
    if (mode == Mode.PLAY) {
      stickCx = left + 0.115f * w
      stickCy = bottom - 0.19f * h
      stickR = 0.075f * unit * s
      // 右手拇指区：破坏那颗粒子最大、位置最靠下，其余按用得多的程度往上排。
      // 这些坐标写的是**按钮中心**离右下有多远，所以必须用 rc()；早先用 rr() 当左上角，
      // 破坏那颗算下来右边界 2696.7、下边界 1276.8，而屏只有 2608x1200——两颗边都出屏。
      addSlot("attack", "破坏", rc(right - 0.078f * w * s, bottom - 0.086f * h * s, 0.112f * w * s, 0.150f * h * s))
      addSlot("use", "放置", rc(right - 0.196f * w * s, bottom - 0.128f * h * s, 0.096f * w * s, 0.130f * h * s))
      addSlot("jump", "跳跃", rc(right - 0.070f * w * s, bottom - 0.230f * h * s, 0.096f * w * s, 0.130f * h * s))
      addSlot("sneak", "潜行", rc(right - 0.190f * w * s, bottom - 0.250f * h * s, 0.090f * w * s, 0.120f * h * s))
      addSlot("sprint", "疾跑", rc(right - 0.292f * w * s, bottom - 0.150f * h * s, 0.090f * w * s, 0.120f * h * s))
      addSlot("fly", "飞行", rc(right - 0.070f * w * s, bottom - 0.360f * h * s, 0.090f * w * s, 0.120f * h * s))
      val hb = 0.032f * w * s
      var hx = left + 0.30f * w
      for (i in 0 until 9) {
        addSlot("slot_" + (i + 1), (i + 1).toString(), rr(hx, top + gap, hb, chipH))
        hx += hb + gap * 0.6f
      }
      addSlot("wheel_up", "滚+", rr(hx, top + gap, hb, chipH))
      addSlot("wheel_down", "滚-", rr(hx + hb + gap * 0.6f, top + gap, hb, chipH))
      keyRow(INTERFACE_KEYS, iw, chipH, gap, left + 0.30f * w, right, bottom)
    } else {
      // 指针模式：左/中/右竖排在右边缘，位置不动，练得出肌肉记忆。
      val mb = 0.052f * w * s
      addSlot("attack", "左键", rr(right - mb * 2.0f - gap, top + 0.34f * h, mb * 2.0f, chipH * 1.4f))
      addSlot("use", "右键", rr(right - mb * 2.0f - gap, top + 0.34f * h + chipH * 1.6f, mb * 2.0f, chipH * 1.4f))
      addSlot("pick_block", "中键", rr(right - mb * 2.0f - gap, top + 0.34f * h + chipH * 3.2f, mb * 2.0f, chipH * 1.4f))
      keyRow(POINTER_KEYS, iw, chipH, gap, left + 0.04f * w, right, bottom)
    }
  }

  /** 底部接口行：从右往左铺，铺到左边越界就换上一行。原来是从右上角那颗的右边界往右长，七颗里有三颗整个出屏。 */
  private fun keyRow(
    keys: List<Pair<String, String>>,
    iw: Float,
    ih: Float,
    gap: Float,
    minX: Float,
    right: Float,
    bottom: Float,
  ) {
    var x = right - gap
    var y = bottom - gap - ih
    bottomRowLeft = x
    bottomRowTop = y
    for ((id, name) in keys) {
      if (x - iw < minX) {
        x = right - gap
        y -= ih + gap
        bottomRowTop = y
      }
      addSlot(id, name, RectF(x - iw, y, x, y + ih))
      x -= iw + gap
      bottomRowLeft = x
    }
  }

  private fun addSlot(id: String, name: String, r: RectF) {
    place(r)
    slots.add(Slot(id, name, r, bindNames[id]))
  }

  /** 兜底：任何分辨率、任何一次转屏都不许把按钮留在屏外或系统栏下面。 */
  private fun place(r: RectF) {
    var dx = 0f
    var dy = 0f
    if (r.right > safeR) dx = safeR - r.right
    if (r.left + dx < safeL) dx = safeL - r.left
    if (r.bottom > safeB) dy = safeB - r.bottom
    if (r.top + dy < safeT) dy = safeT - r.top
    if (dx != 0f || dy != 0f) r.offset(dx, dy)
  }

  /** 中心语义：`(cx, cy)` 是按钮中心。 */
  private fun rc(cx: Float, cy: Float, w: Float, h: Float) =
    RectF(cx - w / 2f, cy - h / 2f, cx + w / 2f, cy + h / 2f)

  private fun rr(x: Float, y: Float, w: Float, h: Float) = RectF(x, y, x + w, y + h)

  private fun rectTo(target: RectF, x: Float, y: Float, w: Float, h: Float) {
    target.set(x, y, x + w, y + h)
  }

  // -------------------------------------------------------------------------
  // 绘制
  // -------------------------------------------------------------------------

  override fun onDraw(canvas: Canvas) {
    if (!ready) return
    // 状态栏会随通知栏下拉、沉浸式切换、转屏而变，这里补一次轮询：监听器没被派发时也能跟上。
    if (readInsets()) layout(width.toFloat(), height.toFloat())
    if (!shown) {
      drawChip(canvas, restoreRect, "唤出")
      return
    }
    for (slot in slots) {
      val held = pressing.containsValue(slot.id)
      fill.color = if (held) Color.argb(205, 90, 190, 255) else Color.argb(105, 24, 28, 36)
      canvas.drawRoundRect(slot.rect, 14f, 14f, fill)
      stroke.color = Color.argb(150, 255, 255, 255)
      canvas.drawRoundRect(slot.rect, 14f, 14f, stroke)
      // 有角标时主字往上让半格，否则两颗字在中间叠成一团。
      val dy = if (slot.bind == null) label.textSize / 3f else -hint.textSize * 0.35f
      canvas.drawText(slot.text, slot.rect.centerX(), slot.rect.centerY() + dy, label)
      if (slot.bind != null) {
        canvas.drawText(
          slot.bind, slot.rect.right - hint.textSize * 0.35f,
          slot.rect.top + hint.textSize * 1.05f, hint,
        )
      }
    }
    drawChip(canvas, panelRect, "面板")
    drawChip(canvas, modeRect, if (mode == Mode.PLAY) "操作" else "指针")
    drawChip(canvas, hideRect, "隐藏")

    if (mode == Mode.PLAY) {
      fill.color = Color.argb(85, 24, 28, 36)
      canvas.drawCircle(stickCx, stickCy, stickR, fill)
      stroke.color = Color.argb(160, 255, 255, 255)
      canvas.drawCircle(stickCx, stickCy, stickR, stroke)
      fill.color = Color.argb(195, 90, 190, 255)
      canvas.drawCircle(stickCx + stickVec.x * stickR, stickCy + stickVec.y * stickR, stickR * 0.42f, fill)
    }

    // 两种模式都画光标：操作模式下破坏/放置也是打在这里，光标偏了手感就全偏了。
    val cx = cursorX / scaleX
    val cy = cursorY / scaleY
    stroke.color = Color.argb(235, 255, 92, 92)
    stroke.strokeWidth = 3f
    val arm = 18f * uiScale
    canvas.drawLine(cx - arm, cy, cx + arm, cy, stroke)
    canvas.drawLine(cx, cy - arm, cx, cy + arm, stroke)
    canvas.drawCircle(cx, cy, arm * 0.55f, stroke)
    stroke.strokeWidth = 2f

    // 两行字都得留在安全区里。原来 hint 是默认的左对齐、起点又取在屏幕中线，
    // 于是「左摇杆走路…」和注入层状态那串都从中间往右长，后半截直接出了屏。
    hint.textAlign = Paint.Align.CENTER
    canvas.drawText(
      if (mode == Mode.PLAY) "左摇杆走路 · 空白处拖动转视角 · 「面板」里看可做操作并改键位"
      else "拖动移动光标 · 单击=左键 · 双指上下滑=滚轮",
      (safeL + minOf(bottomRowLeft, safeR)) / 2f,
      bottomRowTop - 8f,
      hint,
    )
    hint.textAlign = Paint.Align.RIGHT
    val avail = (safeR - safeL - 4f).coerceAtLeast(0f)
    // 一行塞不下就别用省略号把后半截砍掉：windowID、来源、窗口尺寸正是「点了没反应」时
    // 唯一要看的那几个字，砍掉等于没写。在「，光标=」处折成两行。
    val cut = lastStateLine.indexOf("，光标=")
    val lines = if (cut > 0) {
      listOf(lastStateLine.substring(0, cut), lastStateLine.substring(cut + 1))
    } else {
      listOf(lastStateLine)
    }
    var lineTop = panelRect.bottom + hint.textSize + 4f
    for (raw in lines) {
      val n = hint.breakText(raw, 0, raw.length, false, avail, null)
      canvas.drawText(
        if (n < raw.length) raw.substring(0, n) + "…" else raw,
        safeR - 2f,
        lineTop,
        hint,
      )
      lineTop += hint.textSize + 2f
    }
    hint.textAlign = Paint.Align.LEFT
  }

  private fun drawChip(canvas: Canvas, r: RectF, name: String) {
    fill.color = Color.argb(150, 20, 60, 40)
    canvas.drawRoundRect(r, 12f, 12f, fill)
    stroke.color = Color.argb(170, 255, 255, 255)
    canvas.drawRoundRect(r, 12f, 12f, stroke)
    canvas.drawText(name, r.centerX(), r.centerY() + label.textSize / 3f, label)
  }

  // -------------------------------------------------------------------------
  // 触摸
  // -------------------------------------------------------------------------

  override fun onTouchEvent(event: MotionEvent): Boolean {
    if (!ready) return false
    if (!shown) {
      // 收起状态下这颗角标之外全交给游戏：返回 false 让父布局把事件发给 SDLSurface。
      if (event.actionMasked == MotionEvent.ACTION_DOWN && restoreRect.contains(event.x, event.y)) {
        makeVisible()
        return true
      }
      return false
    }
    when (event.actionMasked) {
      MotionEvent.ACTION_DOWN -> down(event, event.actionIndex, true)
      MotionEvent.ACTION_POINTER_DOWN -> down(event, event.actionIndex, false)
      MotionEvent.ACTION_MOVE -> move(event)
      MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL -> up(event)
    }
    invalidate()
    return true
  }

  private fun down(event: MotionEvent, index: Int, primary: Boolean) {
    val id = event.getPointerId(index)
    val x = event.getX(index)
    val y = event.getY(index)
    hit(x, y)?.let { slot ->
      pressing[id] = slot.id
      pressSlot(slot.id, true)
      return
    }
    // 控制位只认第一根手指。指针模式的双指滚轮要的就是第二指落下（见下面 wheelId 那支），
    // 而模式/面板/收起这三颗都在顶排同一条 y 带上，第二指落偏一点就会被当成"按了模式键"，
    // 表现为没人碰它自己从指针跳到操作。虚拟按键槽不受此限——按住 W 再点跳跃要的就是多指。
    if (primary) {
      if (modeRect.contains(x, y)) {
        // 手动切 = 玩家要自己说了算，自动跟随让位，直到下一次界面开合再交还（见 followGui）。
        autoFollowGui = false
        applyMode(if (mode == Mode.PLAY) Mode.POINTER else Mode.PLAY)
        return
      }
      if (panelRect.contains(x, y)) {
        openPanel()
        return
      }
      if (hideRect.contains(x, y)) {
        shown = false
        prefs.edit().putBoolean(KEY_SHOWN, false).apply()
        releaseAll()
        // 不能设成 GONE——GONE 的 View 收不到触摸，就再也唤不回来了。
        invalidate()
        return
      }
    }
    if (mode == Mode.PLAY) {
      if (inStick(x, y) && stickId == INVALID) {
        stickId = id
        moveStick(x, y)
      } else if (lookId == INVALID) {
        lookId = id
        lastLookX = x
        lastLookY = y
      }
    } else if (dragId == INVALID) {
      dragId = id
      lastDragX = x
      lastDragY = y
      dragMoved = false
      wheelId = INVALID
      warpCursorTo(x, y)
    } else if (wheelId == INVALID) {
      // 第二根手指落下来 = 滚轮手势，第一根继续拖光标。
      wheelId = id
      wheelAcc = 0f
      lastLookY = y
    }
  }

  /**
   * 手指落在哪，光标就到哪。`up()` 里「没拖动过就算单击」发的是 attack/使用，而《Minecraft》
   * 的点击看的是**光标所在的那一格**，不是手指坐标——不挪的话，手指点 A 格、手里剑砍在 B 格，
   * 原地轻点永远打不到想看的东西。走的是已有的相对量接口，所以 Rust 侧 `clamp_cursor`
   * 的夹取照样生效，挪完再回读一次，画出来的和发出去的是同一份。
   */
  private fun warpCursorTo(x: Float, y: Float) {
    if (!ready) return
    syncCursor(true)
    val dx = x * scaleX - cursorX
    val dy = y * scaleY - cursorY
    if (dx != 0f || dy != 0f) {
      SdlMinecraftActivity.nativeCursorMove(dx, dy)
      syncCursor(false)
    }
  }

  private fun move(event: MotionEvent) {
    for (i in 0 until event.pointerCount) {
      val id = event.getPointerId(i)
      val x = event.getX(i)
      val y = event.getY(i)
      when (id) {
        stickId -> moveStick(x, y)
        lookId -> {
          SdlMinecraftActivity.nativeLook(x - lastLookX, y - lastLookY)
          lastLookX = x
          lastLookY = y
        }
        dragId -> {
          val dx = x - lastDragX
          val dy = y - lastDragY
          if (!dragMoved && dx * dx + dy * dy > DRAG_SLOPE * DRAG_SLOPE) dragMoved = true
          SdlMinecraftActivity.nativeCursorMove(dx * scaleX, dy * scaleY)
          lastDragX = x
          lastDragY = y
          syncCursor(false)
        }
        wheelId -> {
          wheelAcc += y - lastLookY
          lastLookY = y
          // 攒够一格的距离才发一次，跟桌面上滚一格的手感对得上。
          while (wheelAcc > WHEEL_PX) {
            SdlMinecraftActivity.nativeWheel(0f, 1f)
            wheelAcc -= WHEEL_PX
          }
          while (wheelAcc < -WHEEL_PX) {
            SdlMinecraftActivity.nativeWheel(0f, -1f)
            wheelAcc += WHEEL_PX
          }
        }
      }
    }
  }

  private fun up(event: MotionEvent) {
    val id = event.getPointerId(event.actionIndex)
    pressing.remove(id)?.let { pressSlot(it, false) }
    when (id) {
      stickId -> {
        stickId = INVALID
        stickVec.set(0f, 0f)
        SdlMinecraftActivity.nativeStickMove(0f, 0f)
      }
      lookId -> lookId = INVALID
      dragId -> {
        dragId = INVALID
        // 没拖动过的按下就是「单击」：菜单里点确认全靠它。
        if (!dragMoved) {
          SdlMinecraftActivity.nativeAction("attack", true)
          SdlMinecraftActivity.nativeAction("attack", false)
        }
        dragMoved = false
      }
      wheelId -> wheelId = INVALID
    }
  }

  /**
   * 一颗按钮落下去该干什么。三个 id 不在动作目录里，是因为 MC 根本没有对应的键：
   * 飞行 = 连点两下跳跃，滚轮 ± = 直接发滚轮事件，聊天/指令 = 先弹我们自己的输入框。
   */
  private fun pressSlot(id: String, down: Boolean) {
    when (id) {
      "fly" -> if (down) flightToggle()
      "wheel_up" -> if (down) SdlMinecraftActivity.nativeWheel(0f, 1f)
      "wheel_down" -> if (down) SdlMinecraftActivity.nativeWheel(0f, -1f)
      "chat" -> if (down) openChatSheet(null)
      "command" -> if (down) openChatSheet("/")
      else -> if (!SdlMinecraftActivity.nativeAction(id, down)) {
        Log.w(TAG, "动作 $id(${if (down) "按下" else "松开"}) 没送出去")
      }
    }
  }

  private fun moveStick(x: Float, y: Float) {
    var vx = (x - stickCx) / stickR
    var vy = (y - stickCy) / stickR
    val len = sqrt(vx * vx + vy * vy)
    if (len > 1f) {
      vx /= len
      vy /= len
    }
    stickVec.set(vx, vy)
    SdlMinecraftActivity.nativeStickMove(vx, vy)
  }

  private fun inStick(x: Float, y: Float): Boolean {
    val dx = x - stickCx
    val dy = y - stickCy
    val r = stickR * 1.4f
    return dx * dx + dy * dy <= r * r
  }

  /** 后画的按钮优先命中，底边那一排不会被大面积的摇杆圈吃掉。 */
  private fun hit(x: Float, y: Float): Slot? = slots.lastOrNull { it.rect.contains(x, y) }

  /** 创造模式飞行开关 = 连点两下跳跃；间隔太短 MC 会并成一次，太长就真跳了一下。 */
  private fun flightToggle() {
    SdlMinecraftActivity.nativeAction("jump", true)
    SdlMinecraftActivity.nativeAction("jump", false)
    postDelayed({
      SdlMinecraftActivity.nativeAction("jump", true)
      SdlMinecraftActivity.nativeAction("jump", false)
    }, 90L)
  }

  /** 面板上那颗「隐藏」被点掉之后，留一颗能被再叫回来的小角标。 */
  fun makeVisible() {
    shown = true
    prefs.edit().putBoolean(KEY_SHOWN, true).apply()
    relayout()
    invalidate()
  }

  // -------------------------------------------------------------------------
  // 「可执行操作」面板 + 自定义映射
  // -------------------------------------------------------------------------

  /**
   * 面板干两件事：把当前能做的操作**列在屏幕上**（中文名 + 一句说明 + 现在绑的键 + 按住还是点按），
   * 以及当场改绑定。数据来自 Rust 的动作目录，所以不存在第二套真相——面板写着什么键，
   * 按下去发出去的就是什么键。
   */
  private fun openPanel() {
    val json = SdlMinecraftActivity.nativeActionCatalog() ?: return
    val root = JSONObject(json)
    val actions = root.getJSONArray("actions")
    val options = root.getJSONArray("options")
    val groups = root.getJSONArray("groups")

    val list = LinearLayout(owner).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(28, 8, 28, 8)
    }
    list.addView(TextView(owner).apply {
      text = "点一行改键位，长按一行恢复该条默认。手感参数在下面。"
    })

    for (gi in 0 until groups.length()) {
      val group = groups.getString(gi)
      list.addView(sectionTitle(group))
      for (ai in 0 until actions.length()) {
        val a = actions.getJSONObject(ai)
        if (a.getString("group") != group) continue
        val id = a.getString("id")
        val row = TextView(owner).apply {
          val hold = if (a.getBoolean("hold")) "按住" else "点按"
          text = "${a.getString("label")} · 现在=${a.getString("name")} · $hold\n${a.getString("desc")}"
          textSize = 13f
          setPadding(0, 10, 0, 10)
        }
        row.setOnClickListener { pickKey(id, a.getString("label"), options) }
        row.setOnLongClickListener {
          applyBinding(id, a.getJSONObject("default"))
          true
        }
        list.addView(row)
      }
    }

    list.addView(sectionTitle("手感"))
    list.addView(numberBox("视角灵敏度（默认 0.55，越大转得越快）", KEY_SENS) {
      sensitivity = it
      applyTuning()
    })
    list.addView(numberBox("单次拖动上限（默认 45，防甩飞）", KEY_MAX_STEP) {
      maxStep = it
      applyTuning()
    })
    list.addView(numberBox("摇杆死区（默认 0.28，越小越灵敏）", KEY_DEAD_ZONE) {
      deadZone = it
      applyTuning()
    })
    list.addView(numberBox("按钮与字体大小（默认 1.0）", KEY_SCALE) {
      if (it in 0.6f..2.0f) {
        uiScale = it
        relayout()
      }
    })
    list.addView(CheckBox(owner).apply {
      text = "上下视角反转"
      isChecked = invertY
      setOnCheckedChangeListener { _, on ->
        invertY = on
        prefs.edit().putBoolean(KEY_INVERT_Y, on).apply()
        applyTuning()
      }
    })
    list.addView(Button(owner).apply {
      text = "全部恢复默认键位"
      setOnClickListener {
        if (ready) SdlMinecraftActivity.nativeKeymapApply("{}")
        prefs.edit().putString(KEY_KEYMAP, "{}").apply()
        reopenPanel()
      }
    })
    list.addView(Button(owner).apply {
      text = "注入层状态"
      setOnClickListener {
        lastStateLine = SdlMinecraftActivity.nativeInputState() ?: "注入层未就绪"
        Log.i(TAG, lastStateLine)
        invalidate()
      }
    })

    panelDialog = AlertDialog.Builder(owner)
      .setTitle("可执行操作与键位")
      .setView(ScrollView(owner).apply {
        addView(list, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
      })
      .setNegativeButton("关闭", null)
      .show()
  }

  private fun sectionTitle(title: String) = TextView(owner).apply {
    text = title
    setTextColor(Color.argb(255, 90, 150, 220))
    textSize = 15f
    setPadding(0, 20, 0, 2)
  }

  private fun numberBox(hintText: String, key: String, onValue: (Float) -> Unit) =
    EditText(owner).apply {
      hint = hintText
      inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
      val saved = prefs.getFloat(key, 0f)
      if (saved > 0f) setText(saved.toString())
      textSize = 13f
      addTextChangedListener(object : android.text.TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
        override fun afterTextChanged(s: android.text.Editable?) {
          val value = s?.toString()?.toFloatOrNull() ?: return
          prefs.edit().putFloat(key, value).apply()
          onValue(value)
        }
      })
    }

  private fun reopenPanel() {
    panelDialog?.dismiss()
    panelDialog = null
    openPanel()
  }

  /** 选一颗键/鼠标键换上去。JSON 里 kind 是字符串（`key` / `button`），到 JNI 才折成 int。 */
  private fun pickKey(id: String, title: String, options: JSONArray) {
    val names = Array(options.length()) { options.getJSONObject(it).getString("name") }
    AlertDialog.Builder(owner)
      .setTitle("$title 绑定到")
      .setItems(names) { _, which -> applyBinding(id, options.getJSONObject(which)) }
      .setNegativeButton("取消", null)
      .show()
  }

  private fun applyBinding(id: String, choice: JSONObject) {
    val kind = if (choice.getString("kind") == "button") 1 else 0
    if (!ready || !SdlMinecraftActivity.nativeSetBinding(id, kind, choice.getInt("code"))) {
      Log.w(TAG, "改键位失败：$id → $choice")
      return
    }
    prefs.edit().putString(KEY_KEYMAP, SdlMinecraftActivity.nativeKeymapJson()).apply()
    refreshBindNames()
    reopenPanel()
  }

  // -------------------------------------------------------------------------
  // 聊天 / 指令 / 开作弊
  // -------------------------------------------------------------------------

  /**
   * 先弹我们自己的输入框，再把「开框 → 文本 → 回车」按顺序排进事件队列。MC 是轮询取事件的，
   * 顺序天然就是这三步，所以不需要等聊天界面真的开出来。文本走 `TEXT_INPUT`（分派表里的 771），
   * 与桌面上用输入法打字是同一通道。
   */
  private fun openChatSheet(prefill: String?) {
    val box = EditText(owner).apply {
      hint = "例：/gamemode creative、/op 你的名字、大家好"
      inputType = InputType.TYPE_CLASS_TEXT
      setText(prefill ?: "")
      setSelection(length())
    }
    val row = LinearLayout(owner).apply { orientation = LinearLayout.HORIZONTAL }
    for ((command, name) in PRESETS) {
      row.addView(Button(owner).apply {
        text = name
        textSize = 11f
        minWidth = 0
        minimumWidth = 0
        setPadding(10, 0, 10, 0)
        setOnClickListener {
          box.setText(command)
          box.setSelection(box.text.length)
        }
      })
    }
    val body = LinearLayout(owner).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(24, 8, 24, 0)
      addView(box)
      // 预设会越加越多，横屏宽度有限——横向滚动比挤成一条细字安全。
      addView(android.widget.HorizontalScrollView(owner).apply { addView(row) })
      addView(TextView(owner).apply {
        text = "生存存档开作弊：暂停 →「对局域网开放」→ 允许作弊 → 创建局域网游戏，之后指令直接可用。"
        textSize = 12f
      })
    }
    AlertDialog.Builder(owner)
      .setTitle(if (prefill?.startsWith("/") == true) "发消息 / 发指令" else "发消息")
      .setView(body)
      .setPositiveButton("发送") { _, _ -> sendLine(box.text.toString()) }
      .setNeutralButton("只开聊天框") { _, _ ->
        // 走到 MC 自己的输入路径上（SDL 会去叫系统输入法），拿来对照我们这条通道好不好用。
        SdlMinecraftActivity.nativeAction("chat", true)
        SdlMinecraftActivity.nativeAction("chat", false)
      }
      .setNegativeButton("取消", null)
      .show()
  }

  /** 送一行文本进游戏并提交。以 `/` 开头的走「指令」键开框，前缀就不必再打一遍。 */
  private fun sendLine(raw: String) {
    val line = raw.trim()
    if (line.isEmpty() || !ready) return
    if (line.startsWith("/")) {
      SdlMinecraftActivity.nativeAction("command", true)
      SdlMinecraftActivity.nativeAction("command", false)
      SdlMinecraftActivity.nativePushText(line.removePrefix("/"))
    } else {
      SdlMinecraftActivity.nativeAction("chat", true)
      SdlMinecraftActivity.nativeAction("chat", false)
      SdlMinecraftActivity.nativePushText(line)
    }
    postDelayed({
      SdlMinecraftActivity.nativeAction("enter", true)
      SdlMinecraftActivity.nativeAction("enter", false)
    }, 40L)
  }

  companion object {
    private const val TAG = "aurora-input"
    private const val PREFS = "aurora_input"
    private const val KEY_MODE = "mode"
    private const val KEY_SHOWN = "shown"
    private const val KEY_SCALE = "ui_scale"
    private const val KEY_SENS = "sensitivity"
    private const val KEY_MAX_STEP = "max_step"
    private const val KEY_DEAD_ZONE = "dead_zone"
    private const val KEY_INVERT_Y = "invert_y"
    private const val KEY_KEYMAP = "keymap"
    private const val INVALID = -1
    private const val PROBE_TRIES = 40
    private const val PROBE_MS = 200L
    private const val STATE_MS = 500L
    /** `nativeWindowGrab()` 的位，和 `android_input.rs` 那份一一对应。 */
    private const val BIT_WIN = 1
    private const val BIT_GRAB = 8
    private const val BIT_REL = 16
    private const val WHEEL_PX = 60f
    private const val DRAG_SLOPE = 12f

    /** 底边那排界面键：聊天/指令走自己的输入框，所以这里只留直接发键的那些。 */
    private val INTERFACE_KEYS = listOf(
      "inventory" to "背包", "pause" to "暂停", "drop" to "丢弃", "debug" to "F3",
      "perspective" to "视角", "chat" to "聊天", "command" to "指令"
    )
    private val POINTER_KEYS = listOf(
      "inventory" to "背包", "pause" to "暂停", "chat" to "聊天", "command" to "指令",
      "drop" to "丢弃", "slot_1" to "1", "slot_5" to "5", "slot_9" to "9"
    )

    /** 预设只填进输入框、不直接发——`/op` 要玩家名，看一眼再改比盲发安全。 */
    private val PRESETS = listOf(
      "/gamemode creative" to "创造",
      "/gamemode survival" to "生存",
      "/op " to "op",
      "/gamerule keepInventory true" to "不掉落",
      "/time set day" to "白天",
      "/difficulty peaceful" to "和平",
      "/weather clear" to "晴天",
      "/kill @e[type=!player]" to "清怪"
    )
  }
}
