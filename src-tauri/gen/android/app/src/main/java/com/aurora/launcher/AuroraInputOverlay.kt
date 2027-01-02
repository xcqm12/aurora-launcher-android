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
import kotlin.math.abs
import kotlin.math.roundToInt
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
 * 是按 id 现查绑定的，所以改完立刻生效，不需要重启游戏。换键那一页是**一把 108 键的键盘**
 * （功能 16 + 主键 61 + 编辑 6 + 方向 4 + 小键盘 17 + 媒体 4），按物理分区成排摆出来，
 * 不是 108 个平铺的字符。
 *
 * 还能改「长什么样」：面板里的「布局编辑」进来之后，键帽可以拖动挪位置、拖右下角改大小、
 * 点右上角 × 删掉，「＋新增」造一颗玩家自己的按钮（id 前缀 `cu-`，绑定照样进 Rust 那张覆盖表，
 * 所以它和内置那 27 条走的是同一条发事件的路）。位置按**占安全区宽高的比例**存盘，转屏、
 * 换分辨率、改缩放都不会把按钮留在屏外或系统栏底下。没编辑过的设备仍然走写死的出厂几何，
 * 像素级与上一版一致。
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

  /**
   * 一颗按钮的**几何**：中心点与宽高，全部按「占安全区宽高的比例」记（0..1）。
   * 与「绑定」无关——发什么键在 Rust 的覆盖表里，这里只决定它长在屏幕哪儿、多大。
   * 用 Float 而不是 Double：整套算术都跟 `RectF` 的 Float 打交道，混类型在 Kotlin 里要逐处转换。
   * `stick = true` 那条是摇杆底盘，`w` 存的是直径、`h` 不用。
   */
  private class Spec(
    val id: String,
    val text: String,
    var cx: Float,
    var cy: Float,
    var w: Float,
    var h: Float,
    var stick: Boolean,
  )

  /** 布局编辑态：开起来之后触摸全归编辑层，游戏那边一颗键都不会发出去。 */
  private var editing = false
  private var selected: String? = null
  private var pendingAdd: String? = null
  private var editPid = INVALID
  private var editTargetId: String? = null
  private var editResize = false
  private var editStartCx = 0f
  private var editStartCy = 0f
  private var editDownX = 0f
  private var editDownY = 0f
  /** 第二下按在同一颗上时记下它：松手时几乎没动才算「原地换键」，动了就是拖拽。 */
  private var editTapId: String? = null
  private val editAddRect = RectF()
  private val editResetRect = RectF()
  private val editDoneRect = RectF()

  /** 两种模式各一份布局（操作模式有摇杆和右手区，指针模式只有鼠标键与界面键）。 */
  private var playSpecs: MutableList<Spec>? = null
  private var pointerSpecs: MutableList<Spec>? = null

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
    // 界面一开就会自动切到指针模式（见 followGui）。编辑态别跟它抢：先落盘退出，
    // 否则玩家正在拖的键帽会被另一套布局换掉，松手时写回的是另一模式的比例表。
    if (editing) exitEdit()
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
      val root = JSONObject(json)
      val actions = root.getJSONArray("actions")
      for (i in 0 until actions.length()) {
        val a = actions.getJSONObject(i)
        bindNames[a.getString("id")] = a.getString("name").removePrefix("鼠标")
      }
      // 自定义按钮不占 actions（那还是内置那 27 条），单独一列。不读它的话新增的键帽永远没有角标。
      val custom = root.optJSONArray("custom") ?: JSONArray()
      for (i in 0 until custom.length()) {
        val c = custom.getJSONObject(i)
        bindNames[c.getString("id")] = c.getString("name").removePrefix("鼠标")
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

    // 编辑模式的工具条占住顶排同一行带（此时面板/模式/隐藏三颗不画，见 onDraw）。
    if (editing) {
      rectTo(editResetRect, left + gap, top + gap, chipW * 1.7f, chipH)
      rectTo(editAddRect, editResetRect.right + gap, top + gap, chipW * 1.7f, chipH)
      rectTo(editDoneRect, right - chipW * 1.7f - gap, top + gap, chipW * 1.7f, chipH)
    }
    val stored = specsOf(mode)
    if (stored != null) {
      layoutFromSpecs(stored, right - left, bottom - top, left, top, s)
      return
    }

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

  /**
   * 这一模式现在按哪份比例表摆。内存里那份优先（编辑中改的就是它），其次读存档；
   * 两处都没有就返回 null，让 [layout] 走写死的出厂几何。
   */
  private fun specsOf(m: Mode): MutableList<Spec>? {
    val cached = if (m == Mode.PLAY) playSpecs else pointerSpecs
    if (cached != null) return cached
    val loaded = parseSpecs(prefs.getString(if (m == Mode.PLAY) KEY_LAYOUT_PLAY else KEY_LAYOUT_POINTER, null))
      ?: return null
    if (m == Mode.PLAY) playSpecs = loaded else pointerSpecs = loaded
    return loaded
  }

  /** 按比例表摆：中心点是「安全区内第几个百分比」，大小再乘一次全局缩放。 */
  private fun layoutFromSpecs(list: List<Spec>, sw: Float, sh: Float, left: Float, top: Float, s: Float) {
    // 玩家可以把摇杆删掉。半径不归零的话下面那圈会留在原地，还会吃掉本该给视角的触摸。
    stickR = 0f
    for (sp in list) {
      val cx = left + sp.cx * sw
      val cy = top + sp.cy * sh
      if (sp.stick) {
        stickCx = cx
        stickCy = cy
        stickR = (sp.w * sw * s / 2f).coerceAtLeast(48f)
        continue
      }
      addSlot(
        sp.id, sp.text,
        rc(cx, cy, (sp.w * sw * s).coerceAtLeast(28f), (sp.h * sh * s).coerceAtLeast(28f)),
      )
    }
  }

  /** 读比例表。坏 JSON、空表都当「没有存档」处理，回出厂几何——一次写坏不能废掉整层。 */
  private fun parseSpecs(text: String?): MutableList<Spec>? {
    if (text.isNullOrEmpty()) return null
    return try {
      val arr = JSONArray(text)
      val out = mutableListOf<Spec>()
      for (i in 0 until arr.length()) {
        val o = arr.getJSONObject(i)
        val id = o.optString("id")
        if (id.isEmpty()) continue
        out.add(
          Spec(
            id,
            o.optString("text").ifEmpty { id },
            o.optDouble("cx", 0.5).toFloat().coerceIn(0f, 1f),
            o.optDouble("cy", 0.5).toFloat().coerceIn(0f, 1f),
            o.optDouble("w", 0.08).toFloat().coerceIn(0.02f, 1f),
            o.optDouble("h", 0.11).toFloat().coerceIn(0.02f, 1f),
            o.optBoolean("stick", false),
          )
        )
      }
      if (out.isEmpty()) null else out
    } catch (t: Throwable) {
      Log.w(TAG, "布局存档读不动，这轮按出厂几何摆：${t.javaClass.simpleName}")
      null
    }
  }

  private fun saveAllLayouts() {
    prefs.edit()
      .putString(KEY_LAYOUT_PLAY, specJson(playSpecs))
      .putString(KEY_LAYOUT_POINTER, specJson(pointerSpecs))
      .apply()
  }

  private fun specJson(list: List<Spec>?): String {
    if (list == null) return ""
    val arr = JSONArray()
    for (sp in list) {
      arr.put(
        JSONObject()
          .put("id", sp.id)
          .put("text", sp.text)
          // 三位小数（千分之一屏）足够，也别让存档长到读盘变慢。
          .put("cx", (sp.cx * 1000f).roundToInt() / 1000.0)
          .put("cy", (sp.cy * 1000f).roundToInt() / 1000.0)
          .put("w", (sp.w * 1000f).roundToInt() / 1000.0)
          .put("h", (sp.h * 1000f).roundToInt() / 1000.0)
          .put("stick", sp.stick)
      )
    }
    return arr.toString()
  }

  /**
   * 把屏幕上正在摆的这套几何折算成比例表，作为编辑的起点。出厂几何是逐颗写死的，
   * 玩家一旦动过布局就改走比例表——**没动过之前永远走写死那条**，所以老设备的画面一个像素都不会变。
   */
  private fun captureDefaults(): MutableList<Spec>? {
    if (slots.isEmpty() || width <= 0 || height <= 0) return null
    val sw = (safeR - safeL).coerceAtLeast(1f)
    val sh = (safeB - safeT).coerceAtLeast(1f)
    val s = if (uiScale > 0f) uiScale else 1f
    val out = mutableListOf<Spec>()
    if (mode == Mode.PLAY && stickR > 0f) {
      out.add(
        Spec(STICK_ID, "摇杆", (stickCx - safeL) / sw, (stickCy - safeT) / sh, stickR * 2f / (sw * s), 0f, true)
      )
    }
    for (slot in slots) {
      out.add(
        Spec(
          slot.id, slot.text,
          (slot.rect.centerX() - safeL) / sw,
          (slot.rect.centerY() - safeT) / sh,
          slot.rect.width() / (sw * s),
          slot.rect.height() / (sh * s),
          false,
        )
      )
    }
    if (mode == Mode.PLAY) playSpecs = out else pointerSpecs = out
    return out
  }

  private fun specOf(id: String?): Spec? = id?.let { key -> editableSpecs()?.firstOrNull { it.id == key } }

  /**
   * 编辑要落笔的那份比例表。「恢复布局」把内存表清空了，这里就地按当前画面重新折算一次，
   * 否则恢复之后拖哪颗都是 [editDrag] 直接 return，看着像整个编辑器坏了。
   */
  private fun editableSpecs(): MutableList<Spec>? = specsOf(mode) ?: captureDefaults()

  /** 千分之一屏，和存档同一个口径，方便拿日志对着 JSON 核。 */
  private fun p3(v: Float) = (v * 1000f).roundToInt() / 1000.0

  private fun allSpecs(): List<Spec> = (playSpecs ?: emptyList()) + (pointerSpecs ?: emptyList())

  // ---- 编辑模式的进入/退出与三个工具 ----

  private fun enterEdit() {
    panelDialog?.dismiss()
    panelDialog = null
    releaseAll()
    shown = true
    prefs.edit().putBoolean(KEY_SHOWN, true).apply()
    if (specsOf(mode) == null) {
      relayout()
      if (captureDefaults() == null) {
        Log.w(TAG, "键帽还没摆出来（宽 $width），先进不了布局编辑")
        return
      }
    }
    editing = true
    selected = null
    relayout()
    Log.i(TAG, "进入布局编辑：点一下选中、再点一下换键，拖中心挪位置，拖右下角改大小，点右上角 × 删除")
  }

  private fun exitEdit() {
    editing = false
    selected = null
    editPid = INVALID
    editTargetId = null
    editTapId = null
    saveAllLayouts()
    relayout()
    invalidate()
    Log.i(TAG, "布局已存盘：操作模式 ${playSpecs?.size ?: 0} 个元素，指针模式 ${pointerSpecs?.size ?: 0} 个元素" +
      "（0 = 这一模式按出厂几何摆）")
  }

  /** 选中键帽右下角的「改大小」把手。 */
  private fun gripOf(r: RectF): RectF {
    val g = minOf(r.width(), r.height()) * 0.38f
    return RectF(r.right - g, r.bottom - g, r.right, r.bottom)
  }

  /** 选中键帽右上角的「删除」把手。 */
  private fun delOf(r: RectF): RectF {
    val g = minOf(r.width(), r.height()) * 0.38f
    return RectF(r.right - g, r.top, r.right, r.top + g)
  }

  /**
   * 选中元素的外框。摇杆不是一个 [Slot]，只能按圆心与半径折成方框，好让 × 与把手共用同一套算法。
   */
  private fun editRect(id: String?): RectF? {
    if (id == null) return null
    if (id == STICK_ID) {
      if (stickR <= 0f) return null
      return RectF(stickCx - stickR, stickCy - stickR, stickCx + stickR, stickCy + stickR)
    }
    return slots.firstOrNull { it.id == id }?.rect
  }

  /** 这一指落在哪个可编辑元素上：摇杆圈让给键帽（后者面积小、更该优先认）。 */
  private fun editTargetAt(x: Float, y: Float): String? {
    hit(x, y)?.let { return it.id }
    if (mode == Mode.PLAY && inStick(x, y)) return STICK_ID
    return null
  }

  private fun textOf(id: String): String =
    specOf(id)?.text ?: slots.firstOrNull { it.id == id }?.text ?: id

  private fun editDown(event: MotionEvent, index: Int) {
    val x = event.getX(index)
    val y = event.getY(index)
    if (editDoneRect.contains(x, y)) {
      exitEdit()
      return
    }
    if (editAddRect.contains(x, y)) {
      addCustomKey()
      return
    }
    if (editResetRect.contains(x, y)) {
      resetLayout()
      return
    }
    // 已经选中的那颗：先认右上角 × 与右下角把手，其余情况按「挪位置」起手。
    val selId = selected
    val sel = editRect(selId)
    if (sel != null) {
      if (delOf(sel).contains(x, y)) {
        removeSpec(selId!!)
        return
      }
      if (gripOf(sel).contains(x, y)) {
        beginDrag(event.getPointerId(index), selId!!, true, sel, x, y)
        return
      }
    }
    val target = editTargetAt(x, y)
    if (target == null) {
      selected = null
      return
    }
    if (target == selId) {
      // 第二下也按「挪位置」起手；只有松手时几乎没动，才当原地换键（见 [editUp]）。
      editTapId = target
      beginDrag(event.getPointerId(index), target, false, editRect(target) ?: return, x, y)
      return
    }
    editTapId = null
    selected = target
    beginDrag(event.getPointerId(index), target, false, editRect(target) ?: return, x, y)
  }

  /**
   * 记住起手势时元素的中心**和手指落点**，之后每帧按「中心 + 手指位移」换算。
   * 只记中心不记手指的话，按下点偏出中心多远，键帽就凭空跳多远。
   */
  private fun beginDrag(
    pid: Int, targetId: String, resize: Boolean, rect: RectF, downX: Float, downY: Float,
  ) {
    editPid = pid
    editTargetId = targetId
    editResize = resize
    editStartCx = rect.centerX()
    editStartCy = rect.centerY()
    editDownX = downX
    editDownY = downY
  }

  private fun editDrag(event: MotionEvent) {
    if (editPid == INVALID) return
    var i = 0
    while (i < event.pointerCount && event.getPointerId(i) != editPid) i++
    if (i == event.pointerCount) return
    val targetId = editTargetId ?: return
    val rect = editRect(targetId) ?: return
    val sp = specOf(targetId) ?: return
    val sw = (safeR - safeL).coerceAtLeast(1f)
    val sh = (safeB - safeT).coerceAtLeast(1f)
    val s = if (uiScale > 0f) uiScale else 1f
    val x = event.getX(i)
    val y = event.getY(i)
    if (editResize) {
      // 绕中心缩放：手指到中心的距离当半边长。摇杆是圆，只吃宽度（直径）。
      val dx = maxOf(abs(x - rect.centerX()), 30f)
      val dy = maxOf(abs(y - rect.centerY()), 30f)
      sp.w = (dx * 2f / (sw * s)).coerceIn(0.03f, 1f)
      if (!sp.stick) sp.h = (dy * 2f / (sh * s)).coerceIn(0.03f, 1f)
    } else {
      sp.cx = ((editStartCx + (x - editDownX) - safeL) / sw).coerceIn(0f, 1f)
      sp.cy = ((editStartCy + (y - editDownY) - safeT) / sh).coerceIn(0f, 1f)
    }
    relayout()
  }

  private fun editUp(event: MotionEvent) {
    if (editPid != INVALID && event.getPointerId(event.actionIndex) == editPid) {
      val tap = editTapId
      val tgt = editTargetId
      val resize = editResize
      val i = event.actionIndex
      editPid = INVALID
      editTargetId = null
      editTapId = null
      val dx = event.getX(i) - editDownX
      val dy = event.getY(i) - editDownY
      val moved = dx * dx + dy * dy > DRAG_SLOPE * DRAG_SLOPE
      // 第二下按在同一颗上、这一指几乎没挪窝 = 原地换键；挪过就是拖完了，别弹键盘。
      if (tap != null && !moved) {
        selected = null
        if (tap == STICK_ID || tap in NO_BIND_IDS) sayNotRebindable(textOf(tap))
        else pickKeyboard(tap, textOf(tap))
      } else if (tgt != null && moved) {
        // 数字回执：光看截图说不清「跟不跟手」，把落点比例打出来才能对着手指坐标算。
        specOf(tgt)?.let { sp ->
          Log.i(TAG, "已${if (resize) "改大小" else "挪位"} $tgt → 中心 (${p3(sp.cx)}, ${p3(sp.cy)}) · " +
            "尺寸 (${p3(sp.w)}, ${p3(sp.h)})，这一指走了 (${dx.roundToInt()}, ${dy.roundToInt()}) px")
        }
      }
      // 松手就落盘，不等「完成」——编辑到一半被系统杀掉也不该白忙一场。
      saveAllLayouts()
    }
  }

  /** 「＋新增」：先起名，再从 108 键的键盘表里挑一颗；**挑中了才真的进布局**，取消不留半个键。 */
  private fun addCustomKey() {
    val box = EditText(owner).apply {
      hint = "按钮上写什么，例：盾牌 / 副手 / 睡觉"
      inputType = InputType.TYPE_CLASS_TEXT
      setText("自定义")
      setSelection(length())
    }
    AlertDialog.Builder(owner)
      .setTitle("新增一颗自定义按键")
      .setView(LinearLayout(owner).apply { setPadding(36, 8, 36, 0); addView(box) })
      .setPositiveButton("下一步 · 从键盘表里选键") { _, _ ->
        val text = box.text.toString().trim().ifEmpty { "自定义" }.take(8)
        pendingAdd = text
        pickKeyboard(newCustomId(), text)
      }
      .setNegativeButton("取消", null)
      .show()
  }

  /** 自定义按钮的 id 前缀必须与 Rust 的 `CUSTOM_PREFIX` 一致，否则绑定存不住也发不出。 */
  private fun newCustomId(): String {
    val known = allSpecs().map { it.id }.toHashSet()
    var id = "cu-" + System.currentTimeMillis().toString(16).takeLast(6)
    while (id in known) {
      id = "cu-" + ((System.nanoTime() and 0xfffffL).toString(16))
    }
    return id
  }

  /** 删一颗按钮：两份布局里都摘掉，`cu-` 的绑定一起忘掉（内置那 27 条只恢复默认、不删）。 */
  private fun removeSpec(id: String) {
    // 当前这一模式按画面折算一份出来再摘（刚「恢复布局」时表是空的）；另一模式只在已有存档时摘。
    editableSpecs()?.removeAll { it.id == id }
    val other = if (mode == Mode.PLAY) pointerSpecs else playSpecs
    other?.removeAll { it.id == id }
    saveAllLayouts()
    if (id.startsWith("cu-") && ready) SdlMinecraftActivity.nativeForgetBinding(id)
    pressing.entries.removeAll { it.value == id }
    selected = null
    relayout()
    Log.i(TAG, "已删除按钮 $id")
  }

  /** 布局恢复出厂：清掉两份比例表，并把自定义按钮的绑定一起忘掉（默认布局里没有它们）。 */
  private fun resetLayout() {
    for (sp in allSpecs().filter { it.id.startsWith("cu-") }) {
      if (ready) SdlMinecraftActivity.nativeForgetBinding(sp.id)
    }
    playSpecs = null
    pointerSpecs = null
    selected = null
    prefs.edit().remove(KEY_LAYOUT_PLAY).remove(KEY_LAYOUT_POINTER).apply()
    relayout()
    invalidate()
    Log.i(TAG, "布局恢复出厂几何")
  }

  private fun sayNotRebindable(text: String) {
    AlertDialog.Builder(owner)
      .setTitle("「$text」不参与换键")
      .setMessage("这颗发的是自家逻辑：飞行 = 连点两下跳跃，滚轮 ± = 直接发滚轮事件，" +
        "《Minecraft》里没有对应的键可以改。它能挪位置、改大小，但不能绑到别的键上。")
      .setPositiveButton("知道", null)
      .show()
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
    if (editing) {
      // 编辑态只画布局相关的东西。面板/模式/隐藏那三颗此刻不参与——它们和工具条挤在同一条带上。
      if (mode == Mode.PLAY && stickR > 0f) {
        fill.color = Color.argb(85, 24, 28, 36)
        canvas.drawCircle(stickCx, stickCy, stickR, fill)
        stroke.color = Color.argb(160, 255, 255, 255)
        canvas.drawCircle(stickCx, stickCy, stickR, stroke)
      }
      selected?.let { id -> editRect(id)?.let { drawSelection(canvas, it) } }
      drawChip(canvas, editResetRect, "恢复布局")
      drawChip(canvas, editAddRect, "＋新增")
      drawChip(canvas, editDoneRect, "完成")
      hint.textAlign = Paint.Align.CENTER
      canvas.drawText(
        "拖中心挪位置 · 拖右下角改大小 · 点右上角 × 删除 · 再点一下换键",
        (safeL + safeR) / 2f,
        editResetRect.bottom + hint.textSize * 1.6f,
        hint,
      )
      hint.textAlign = Paint.Align.LEFT
      return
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

  /** 选中态：一圈高亮 + 右上角 ×（删除）+ 右下角方块（改大小）。纹路用线画，不依赖字体度量。 */
  private fun drawSelection(canvas: Canvas, r: RectF) {
    stroke.color = Color.argb(255, 255, 214, 79)
    stroke.strokeWidth = 4f
    canvas.drawRoundRect(r, 14f, 14f, stroke)
    val grip = gripOf(r)
    val del = delOf(r)
    fill.color = Color.argb(235, 255, 214, 79)
    canvas.drawRoundRect(grip, 8f, 8f, fill)
    fill.color = Color.argb(235, 214, 66, 66)
    canvas.drawRoundRect(del, 8f, 8f, fill)
    stroke.color = Color.WHITE
    stroke.strokeWidth = 3f
    val pad = minOf(del.width(), del.height()) * 0.28f
    canvas.drawLine(del.left + pad, del.top + pad, del.right - pad, del.bottom - pad, stroke)
    canvas.drawLine(del.right - pad, del.top + pad, del.left + pad, del.bottom - pad, stroke)
    // 摇杆是圆的，方框之外再补一个中心点，拖的时候知道自己在拖圆心。
    if (selected == STICK_ID) {
      fill.color = Color.argb(235, 255, 214, 79)
      canvas.drawCircle(r.centerX(), r.centerY(), 8f * uiScale, fill)
    }
    stroke.strokeWidth = 2f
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
    if (editing) {
      // 编辑态一颗键都不该发给游戏，所以整层接管触摸，不进下面那套「按槽位发键 / 摇杆 / 视角」的归属。
      when (event.actionMasked) {
        MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> editDown(event, event.actionIndex)
        MotionEvent.ACTION_MOVE -> editDrag(event)
        else -> editUp(event)
      }
      invalidate()
      return true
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
    if (stickR <= 0f) return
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
    if (stickR <= 0f) return false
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
    val groups = root.getJSONArray("groups")

    val list = LinearLayout(owner).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(28, 8, 28, 8)
    }
    list.addView(TextView(owner).apply {
      text = "点一行改键位（一把 108 键的键表），长按一行恢复该条默认。手感参数在下面。"
    })

    // 布局与键位是两码事：挪位置、改大小、加玩家自己的按钮，全都当场在游戏里做，不用回启动器。
    list.addView(sectionTitle("布局"))
    list.addView(Button(owner).apply {
      text = "布局编辑 · 挪位置 / 改大小 / 删按钮 / 新增自定义按键"
      setOnClickListener {
        panelDialog?.dismiss()
        panelDialog = null
        enterEdit()
      }
    })
    val customButtons = allSpecs().filter { it.id.startsWith("cu-") }
    if (customButtons.isEmpty()) {
      list.addView(TextView(owner).apply {
        text = "还没有自定义按键。进「布局编辑」点「＋新增」，起个名，再从 108 键的键表里挑一颗。"
        textSize = 12f
      })
    } else {
      list.addView(TextView(owner).apply {
        text = "自定义按键 ${customButtons.size} 颗 · 点一行换键，长按删除"
        textSize = 12f
      })
      for (sp in customButtons) {
        val row = TextView(owner).apply {
          // 与键帽角标同一口径：读注入层目录里的 custom 行，没绑过键就直说，不显示一个假键名。
          text = "${sp.text} · 现在=" + (bindNames[sp.id] ?: "没绑键")
          textSize = 13f
          setPadding(0, 10, 0, 10)
        }
        row.setOnClickListener { pickKeyboard(sp.id, sp.text) }
        row.setOnLongClickListener {
          AlertDialog.Builder(owner)
            .setTitle("删除「${sp.text}」？")
            .setMessage("只删这一颗，它的键位绑定一起忘掉；内置那 27 条不受影响。")
            .setPositiveButton("删除") { _, _ ->
              removeSpec(sp.id)
              reopenPanel()
            }
            .setNegativeButton("留着", null)
            .show()
          true
        }
        list.addView(row)
      }
    }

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
        row.setOnClickListener { pickKeyboard(id, a.getString("label")) }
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
      text = "内置键位全部恢复默认（自定义按键不动）"
      setOnClickListener {
        // 原来这里直接 apply("{}")，把玩家自己加的 cu-* 一并清空——布局里那颗按钮还在，
        // 按下去却变成「还没绑任何键」的死键。恢复默认只管内置那 27 条，自定义的留着。
        val current = JSONObject(SdlMinecraftActivity.nativeKeymapJson() ?: "{}")
        val kept = JSONObject()
        for (key in current.keys()) {
          if (key.startsWith("cu-")) kept.put(key, current.get(key))
        }
        if (ready) SdlMinecraftActivity.nativeKeymapApply(kept.toString())
        val saved = if (ready) (SdlMinecraftActivity.nativeKeymapJson() ?: kept.toString()) else kept.toString()
        prefs.edit().putString(KEY_KEYMAP, saved).apply()
        refreshBindNames()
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

  /**
   * 换键那一页：**一把 108 键的键盘**，按物理分区一排一排摆（功能 / 主键五排 / 编辑 / 方向 /
   * 小键盘 / 媒体），每排横向滚动；最后补一排鼠标键。键表是 Rust 的 `KEYBOARD` 直出的，
   * 与键帽角标、存档读回同一个口径，所以不会出现「面板写着 E、键帽发别的键」。
   *
   * 主键盘的 1 与小键盘的 1 是两颗不同的 scancode，《Minecraft》那边也分开认
   * （`INPUT_K_1` / `INPUT_K_KP_1`），所以两排都得给出来、不能合成一排。
   */
  private fun pickKeyboard(id: String, title: String) {
    val json = try {
      SdlMinecraftActivity.nativeActionCatalog()
    } catch (t: Throwable) {
      null
    }
    if (json == null) {
      Log.w(TAG, "读不到键表，「$title」这次不能换键")
      return
    }
    val root = JSONObject(json)
    val keyboard = root.getJSONArray("keyboard")
    val zones = root.getJSONArray("zones")
    val body = LinearLayout(owner).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(24, 8, 24, 8)
    }
    // 先声明再赋值：按钮的点击回调要在弹窗建好之前挂上，dismiss 得等对象存在才调得到。
    var picker: AlertDialog? = null
    val choose: (JSONObject) -> Unit = { choice ->
      // 顺序要紧：先落绑定（新增那条链路在里面把 pendingAdd 消费掉），再关窗——
      // 关窗会走 onDismiss 清 pendingAdd，反过来就先把它清了。
      applyBinding(id, choice, reopen = false)
      picker?.dismiss()
    }
    for (zi in 0 until zones.length()) {
      val zone = zones.getString(zi)
      val caps = ArrayList<JSONObject>()
      for (i in 0 until keyboard.length()) {
        val k = keyboard.getJSONObject(i)
        if (k.getString("zone") == zone) caps.add(k)
      }
      if (caps.isEmpty()) continue
      body.addView(sectionTitle(zone))
      body.addView(keyStrip(caps, choose))
    }
    val mice = ArrayList<JSONObject>()
    val options = root.getJSONArray("options")
    for (i in 0 until options.length()) {
      val o = options.getJSONObject(i)
      if (o.getString("kind") == "button") mice.add(o)
    }
    if (mice.isNotEmpty()) {
      body.addView(sectionTitle("鼠标键（不属于那 108 键）"))
      body.addView(keyStrip(mice, choose))
    }
    picker = AlertDialog.Builder(owner)
      .setTitle("「$title」绑到哪一颗")
      .setView(ScrollView(owner).apply {
        addView(body, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
      })
      .setNegativeButton("取消", null)
      // 取消/按返回键都算放弃：新增那颗不能只留个名字进布局。
      .setOnDismissListener { pendingAdd = null }
      .show()
  }

  /** 一排键帽。窄边距 + 固定小字号，横屏一行放得下小键盘那 17 颗；放不下就横向滚。 */
  private fun keyStrip(caps: List<JSONObject>, onPick: (JSONObject) -> Unit) =
    android.widget.HorizontalScrollView(owner).apply {
      val row = LinearLayout(owner).apply {
        orientation = LinearLayout.HORIZONTAL
        setPadding(12, 0, 12, 0)
      }
      for (k in caps) {
        // JNI 只吃 (kind, code)，kind 在 JSON 里是字符串、到 native 才折成 0/1，这里就把两头都带上。
        val choice = JSONObject()
          .put("kind", k.optString("kind", "key"))
          .put("code", k.getInt("code"))
          .put("name", k.getString("name"))
        row.addView(Button(owner).apply {
          text = k.getString("name")
          textSize = 12f
          minWidth = 0
          minimumWidth = 0
          setPadding(18, 0, 18, 0)
          setOnClickListener { onPick(choice) }
        })
      }
      addView(row, ViewGroup.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    }

  /**
   * 落一条绑定，并把整份覆盖表写回 SharedPreferences（Rust 那边是唯一作者，这里只搬运）。
   * `pendingAdd` 是「＋新增」那一步起的名：**挑中键之后才真的进布局**，所以取消不会留下死键。
   */
  private fun applyBinding(id: String, choice: JSONObject, reopen: Boolean = true) {
    val kind = if (choice.getString("kind") == "button") 1 else 0
    if (!ready || !SdlMinecraftActivity.nativeSetBinding(id, kind, choice.getInt("code"))) {
      Log.w(TAG, "改键位失败：$id → $choice")
      pendingAdd = null
      return
    }
    prefs.edit().putString(KEY_KEYMAP, SdlMinecraftActivity.nativeKeymapJson()).apply()
    val name = pendingAdd
    pendingAdd = null
    if (name != null && id.startsWith("cu-")) {
      placeCustom(id, name, choice.optString("name", choice.getInt("code").toString()))
    }
    refreshBindNames()
    if (reopen) reopenPanel()
  }

  /**
   * 把新增的按钮摆进当前模式的比例表。起点在屏幕中间偏下、按已有颗数错开，免得几颗叠成一坨；
   * 摆完直接选中它，玩家第一件事通常是把它拖到手边。
   */
  private fun placeCustom(id: String, text: String, keyName: String) {
    val specs = specsOf(mode) ?: captureDefaults()
    if (specs == null) {
      Log.w(TAG, "键帽还没摆出来（宽 $width 高 $height），这颗新增按钮只存了绑定、没进布局")
      return
    }
    if (specs.any { it.id == id }) return
    val n = specs.count { !it.stick }
    specs.add(
      Spec(
        id, text,
        (0.40f + 0.11f * (n % 5)).coerceIn(0.06f, 0.94f),
        (0.58f + 0.10f * (n % 3)).coerceIn(0.06f, 0.94f),
        0.09f, 0.13f, false,
      )
    )
    selected = id
    saveAllLayouts()
    Log.i(TAG, "已新增自定义按钮 $id（$text）→ 键 $keyName")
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
    /** 两种模式各一份「布局比例表」的存档键。两条都没有 = 没编辑过 = 走写死的出厂几何。 */
    private const val KEY_LAYOUT_PLAY = "layout_play"
    private const val KEY_LAYOUT_POINTER = "layout_pointer"
    /** 摇杆不是一个动作（它发的是四颗移动键的合成量），但在比例表里占一条自己的 id。 */
    private const val STICK_ID = "__stick"
    /** 这三颗发的是自家逻辑（连点两下跳跃 / 直接发滚轮事件），《Minecraft》里没有对应的键可绑。 */
    private val NO_BIND_IDS = setOf("fly", "wheel_up", "wheel_down")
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
