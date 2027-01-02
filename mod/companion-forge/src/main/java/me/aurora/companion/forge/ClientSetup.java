/*
 * Aurora Launcher 的 Forge 侧 AI 伙伴模组（模组 id aurora_companion）：客户端与服务端两端，伙伴跟随玩家并回传动作结果。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companion.forge;

import net.minecraftforge.api.distmarker.Dist;
import net.minecraftforge.client.event.EntityRenderersEvent;
import net.minecraftforge.eventbus.api.SubscribeEvent;
import net.minecraftforge.fml.common.Mod;

/**
 * 客户端渲染器注册（单独类文件，避免嵌套类被注解扫描漏掉）。
 *
 * @since 1.0.3
 */
@Mod.EventBusSubscriber(modid = AuroraCompanionMod.MOD_ID, bus = Mod.EventBusSubscriber.Bus.MOD, value = Dist.CLIENT)
public final class ClientSetup {
    private ClientSetup() {
    }

    /**
     * 注册小七的 GeckoLib 渲染器；单独一个类文件是因为嵌套类会被注解扫描漏掉。
     */
    @SubscribeEvent
    public static void onRegisterRenderers(EntityRenderersEvent.RegisterRenderers event) {
        event.registerEntityRenderer(AuroraCompanionMod.XIAOQI.get(), XiaoqiGeoRenderer::new);
    }
}
