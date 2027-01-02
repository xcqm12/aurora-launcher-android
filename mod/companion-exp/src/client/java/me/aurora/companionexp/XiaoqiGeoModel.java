/*
 * Aurora Launcher 的实验性 Fabric AI 伙伴模组（模组 id xiaoqi-companion）：独立实体、跟随与动作指令，属实验项目。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companionexp;

import software.bernie.geckolib.model.GeoModel;
import software.bernie.geckolib.renderer.GeoRenderer;

import net.minecraft.client.renderer.RenderType;
import net.minecraft.resources.ResourceLocation;

/**
 * 小七（银铃 · GLM 狐娘）的 GeckoLib 模型入口：geo / texture / animation 三份资源。
 * 资源来自模型工程的转换产物（银铃 bbmodel → Bedrock 几何 + 12 段动画）。
 *
 * @since 1.0.3
 */
public class XiaoqiGeoModel extends GeoModel<XiaoqiEntity> {

    private static final ResourceLocation MODEL =
            ResourceLocation.fromNamespaceAndPath(XiaoqiMod.MOD_ID, "geo/silver_bell.geo.json");
    private static final ResourceLocation TEXTURE =
            ResourceLocation.fromNamespaceAndPath(XiaoqiMod.MOD_ID, "textures/entity/silver_bell.png");
    private static final ResourceLocation ANIMATION =
            ResourceLocation.fromNamespaceAndPath(XiaoqiMod.MOD_ID, "animations/silver_bell.animation.json");

    /**
     * 指向随包的 silver_bell 骨骼模型。
     */
    @Override
    public ResourceLocation getModelResource(XiaoqiEntity animatable, GeoRenderer<XiaoqiEntity> renderer) {
        return MODEL;
    }

    /**
     * 指向 silver_bell 的实体贴图。
     */
    @Override
    public ResourceLocation getTextureResource(XiaoqiEntity animatable, GeoRenderer<XiaoqiEntity> renderer) {
        return TEXTURE;
    }

    /**
     * 指向 silver_bell 的动画表。
     */
    @Override
    public ResourceLocation getAnimationResource(XiaoqiEntity animatable) {
        return ANIMATION;
    }

    /**
     * 用 entityCutoutNoCull：伙伴常站在玩家背后，被视锥裁掉就看不见了。
     */
    @Override
    public RenderType getRenderType(XiaoqiEntity animatable, ResourceLocation texture) {
        return RenderType.entityCutoutNoCull(texture);
    }
}
