/*
 * Aurora Launcher 的 Forge 侧 AI 伙伴模组（模组 id aurora_companion）：客户端与服务端两端，伙伴跟随玩家并回传动作结果。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
package me.aurora.companion.forge;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.MobCategory;
import net.minecraftforge.event.entity.EntityAttributeCreationEvent;
import net.minecraftforge.fml.common.Mod;
import net.minecraftforge.fml.javafmlmod.FMLJavaModLoadingContext;
import net.minecraftforge.fml.loading.FMLEnvironment;
import net.minecraftforge.registries.DeferredRegister;
import net.minecraftforge.registries.ForgeRegistries;
import net.minecraftforge.registries.RegistryObject;

/**
 * Aurora Companion「小七」——Forge 1.20.1 入口。
 *
 * <p>小七是注册在服务端的独立实体（银铃 · GLM 狐娘 GeckoLib 模型）：会自己走路、跟随、
 * 探索、挖掘 / 拾取并把物品交给玩家；所有动作都不再操控玩家角色。客户端只负责聊天、
 * 观察上报与把动作指令发给服务端（{@link CompanionNetwork}）。</p>
 *
 * @since 1.0.3
 */
@Mod(AuroraCompanionMod.MOD_ID)
public class AuroraCompanionMod {
    /**
     * 模组 id，注册表前缀与资源路径都以它为准。
     */
    public static final String MOD_ID = "aurora_companion";

    /**
     * 实体延迟注册器；必须在模组事件总线上注册过，构造器里做的就是这件事。
     */
    public static final DeferredRegister<EntityType<?>> ENTITY_TYPES =
            DeferredRegister.create(ForgeRegistries.ENTITY_TYPES, MOD_ID);

    /**
     * 小七的实体类型：0.6 x 1.85 的碰撞盒、`MISC` 类别、客户端追踪半径 10 区块。
     */
    public static final RegistryObject<EntityType<XiaoqiEntity>> XIAOQI = ENTITY_TYPES.register("xiaoqi",
            () -> EntityType.Builder.<XiaoqiEntity>of(XiaoqiEntity::new, MobCategory.MISC)
                    .sized(0.6F, 1.85F)
                    .clientTrackingRange(10)
                    .build(MOD_ID + ":xiaoqi"));

    /**
     * 模组入口构造：注册实体、挂属性事件、注册网络通道，客户端再拉起本地伙伴桥。
     */
    public AuroraCompanionMod() {
        ENTITY_TYPES.register(FMLJavaModLoadingContext.get().getModEventBus());
        FMLJavaModLoadingContext.get().getModEventBus().addListener(AuroraCompanionMod::onAttributes);
        CompanionNetwork.register();
        if (FMLEnvironment.dist.isClient()) {
            ClientCompanion.init();
        }
    }

    private static void onAttributes(EntityAttributeCreationEvent event) {
        event.put(XIAOQI.get(), XiaoqiEntity.createAttributes().build());
    }
}