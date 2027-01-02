/*
 * Aurora Launcher 的 Forge 侧 AI 伙伴模组（模组 id aurora_companion）：客户端与服务端两端，伙伴跟随玩家并回传动作结果。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companion.forge;

import net.minecraft.server.level.ServerPlayer;
import net.minecraftforge.event.entity.player.PlayerEvent;
import net.minecraftforge.eventbus.api.SubscribeEvent;
import net.minecraftforge.fml.common.Mod;

/**
 * 服务端玩家生命周期事件：登录 / 退出 / 重生 / 换维度时维护小七实体。
 *
 * @since 1.0.3
 */
@Mod.EventBusSubscriber(modid = AuroraCompanionMod.MOD_ID, bus = Mod.EventBusSubscriber.Bus.FORGE)
public final class CompanionEvents {
    private CompanionEvents() {
    }

    /**
     * 登录后在服务器线程上补一只小七——事件线程不能直接改世界。
     */
    @SubscribeEvent
    public static void onLogin(PlayerEvent.PlayerLoggedInEvent event) {
        if (event.getEntity() instanceof ServerPlayer player) {
            player.server.execute(() -> CompanionServer.ensureCompanion(player));
        }
    }

    /**
     * 退出时移除这只玩家的小七，避免留下无主实体。
     */
    @SubscribeEvent
    public static void onLogout(PlayerEvent.PlayerLoggedOutEvent event) {
        if (event.getEntity() instanceof ServerPlayer player) {
            CompanionServer.removeFor(player);
        }
    }

    /**
     * 重生后重挂小七：重生是新实体，旧绑定不再生效。
     */
    @SubscribeEvent
    public static void onRespawn(PlayerEvent.PlayerRespawnEvent event) {
        if (event.getEntity() instanceof ServerPlayer player) {
            player.server.execute(() -> CompanionServer.ensureCompanion(player));
        }
    }

    /**
     * 换维度后把小七挪到新维度，否则它会留在原地看不见玩家。
     */
    @SubscribeEvent
    public static void onChangeDimension(PlayerEvent.PlayerChangedDimensionEvent event) {
        if (event.getEntity() instanceof ServerPlayer player) {
            player.server.execute(() -> CompanionServer.ensureCompanion(player));
        }
    }
}