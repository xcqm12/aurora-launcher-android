/*
 * Aurora Launcher 的 Fabric 侧 AI 伙伴模组（模组 id aurora-companion）：伙伴随玩家进入世界，经启动器本地 HTTP 接口与大模型对话。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companion;

import net.minecraft.client.renderer.entity.EntityRendererProvider;

import software.bernie.geckolib.renderer.GeoEntityRenderer;

/**
 * 小七的渲染器：GeckoLib 骨骼模型 + 网格层（脸颊、眼片、围裙刺绣鲸鱼等 mesh 元素）。
 */
public class XiaoqiGeoRenderer extends GeoEntityRenderer<XiaoqiEntity> {

    public XiaoqiGeoRenderer(EntityRendererProvider.Context context) {
        super(context, new XiaoqiGeoModel());
        this.shadowRadius = 0.5F;
        this.addRenderLayer(new XiaoqiMeshLayer(this));
    }
}
