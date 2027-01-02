/*
 * Aurora Launcher 的实验性 Fabric AI 伙伴模组（模组 id xiaoqi-companion）：独立实体、跟随与动作指令，属实验项目。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companionexp;

import software.bernie.geckolib.renderer.GeoEntityRenderer;

import net.minecraft.client.renderer.entity.EntityRendererProvider;

/**
 * 小七的渲染器：GeckoLib 骨骼模型（银铃 · GLM 狐娘）+ 网格层（脸颊、眼片、围裙刺绣鲸鱼等 mesh 元素）。
 *
 * @since 1.0.3
 */
public class XiaoqiRenderer extends GeoEntityRenderer<XiaoqiEntity> {

    public XiaoqiRenderer(EntityRendererProvider.Context context) {
        super(context, new XiaoqiGeoModel());
        this.shadowRadius = 0.5F;
        this.addRenderLayer(new XiaoqiMeshLayer(this));
    }
}
