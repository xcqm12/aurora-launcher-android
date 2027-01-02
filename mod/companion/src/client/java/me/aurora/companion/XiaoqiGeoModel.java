/*
 * Aurora Launcher 的 Fabric 侧 AI 伙伴模组（模组 id aurora-companion）：伙伴随玩家进入世界，经启动器本地 HTTP 接口与大模型对话。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companion;

import net.minecraft.client.renderer.RenderType;
import net.minecraft.resources.ResourceLocation;

import software.bernie.geckolib.model.GeoModel;

/**
 * 小七（银铃 · GLM 狐娘）的 GeckoLib 模型入口：geo / texture / animation 三份资源。
 * 资源来自模型工程的转换产物（银铃 bbmodel → Bedrock 几何 + 12 段动画）。
 */
public class XiaoqiGeoModel extends GeoModel<XiaoqiEntity> {

    private static final ResourceLocation MODEL =
            ResourceLocation.fromNamespaceAndPath(AuroraCompanionMod.MOD_ID, "geo/silver_bell.geo.json");
    private static final ResourceLocation TEXTURE =
            ResourceLocation.fromNamespaceAndPath(AuroraCompanionMod.MOD_ID, "textures/entity/silver_bell.png");
    private static final ResourceLocation ANIMATION =
            ResourceLocation.fromNamespaceAndPath(AuroraCompanionMod.MOD_ID, "animations/silver_bell.animation.json");

    @Override
    public ResourceLocation getModelResource(XiaoqiEntity animatable) {
        return MODEL;
    }

    @Override
    public ResourceLocation getTextureResource(XiaoqiEntity animatable) {
        return TEXTURE;
    }

    @Override
    public ResourceLocation getAnimationResource(XiaoqiEntity animatable) {
        return ANIMATION;
    }

    @Override
    public RenderType getRenderType(XiaoqiEntity animatable, ResourceLocation texture) {
        return RenderType.entityCutoutNoCull(texture);
    }
}
