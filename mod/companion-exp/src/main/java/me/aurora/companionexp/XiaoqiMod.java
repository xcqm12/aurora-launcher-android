/*
 * Aurora Launcher 的实验性 Fabric AI 伙伴模组（模组 id xiaoqi-companion）：独立实体、跟随与动作指令，属实验项目。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companionexp;

import net.fabricmc.api.ModInitializer;
import net.fabricmc.fabric.api.object.builder.v1.entity.FabricDefaultAttributeRegistry;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.resources.ResourceLocation;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.MobCategory;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * 小七伙伴模组（实验项目 mc-native-exp）——公共侧：
 * 只注册实体类型与属性。实体本身只在客户端生成（幽灵假玩家），
 * 服务端永远看不到它，所以任何服务器都能用。
 *
 * @since 1.0.3
 */
public class XiaoqiMod implements ModInitializer {
    /**
     * 模组 id，注册表前缀与资源路径都以它为准。
     */
    public static final String MOD_ID = "mcne";

    /**
     * 模组自己的 logger，日志以 id 打头，方便在启动器日志里过滤。
     */
    public static final Logger LOGGER = LoggerFactory.getLogger(MOD_ID);

    /**
     * 实体注册用的 id。
     */
    public static final ResourceLocation XIAOQI_ID = ResourceLocation.fromNamespaceAndPath(MOD_ID, "xiaoqi");

    /**
     * 注册出来的实体类型，Fabric 侧没有延迟注册器所以直接进注册表。
     */
    public static final EntityType<XiaoqiEntity> XIAOQI = Registry.register(
            BuiltInRegistries.ENTITY_TYPE,
            XIAOQI_ID,
            EntityType.Builder.<XiaoqiEntity>of(XiaoqiEntity::new, MobCategory.MISC)
                    .sized(0.6f, 1.85f)
                    .clientTrackingRange(10)
                    .build(ResourceKey.create(Registries.ENTITY_TYPE, XIAOQI_ID)));

    /**
     * 通用入口：注册实体类型与属性，渲染器留给客户端入口挂。
     */
    @Override
    public void onInitialize() {
        FabricDefaultAttributeRegistry.register(XIAOQI, XiaoqiEntity.createAttributes());
    }
}
