/*
 * Aurora Launcher 随包分发的 Java 源（编译期不参与构建，运行时按需注入）。
 * 版权 2026 Aurora Launcher contributors，遵循仓库根目录 LICENSE 的 MIT 协议。
 */
import java.io.File;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;

/** Calls optifine.Installer.doInstall(File) for a chosen game directory.
 *  The installer's own main() hard-codes the default .minecraft folder. */
public class AuroraOptiFineDriver {
    /**
     * 按传入的游戏目录调 optifine.Installer.doInstall，绕开官方安装器写死默认 .minecraft 的行为。
     */
    public static void main(String[] args) throws Exception {
        if (args.length < 1) {
            System.err.println("usage: AuroraOptiFineDriver <minecraft dir>");
            System.exit(2);
        }
        File dir = new File(args[0]).getCanonicalFile();
        Class<?> installer = Class.forName("optifine.Installer");
        Constructor<?> ctor = installer.getDeclaredConstructor();
        ctor.setAccessible(true);
        Object instance = ctor.newInstance();
        Method doInstall = installer.getDeclaredMethod("doInstall", File.class);
        doInstall.setAccessible(true);
        doInstall.invoke(instance, dir);
    }
}
