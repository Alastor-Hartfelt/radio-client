import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

import net.minestom.server.Auth;
import net.minestom.server.MinecraftServer;
import net.minestom.server.coordinate.Pos;
import net.minestom.server.entity.GameMode;
import net.minestom.server.event.player.AsyncPlayerConfigurationEvent;
import net.minestom.server.event.player.AsyncPlayerPreLoginEvent;
import net.minestom.server.instance.ChunkLoader;
import net.minestom.server.instance.LightingChunk;
import net.minestom.server.instance.block.Block;

/** Disposable independent loopback target for a single Radio Wisp probe. */
public final class MinestomInterop {
    private static final String FIXTURE = "RadioFixture";
    private static final UUID UUID_FIXTURE =
            UUID.fromString("52616469-6f00-4000-8000-000000000001");

    public static void main(String[] args) throws Exception {
        if (args.length != 1 || !args[0].matches("[1-9][0-9]{3,4}"))
            throw new IllegalArgumentException("Expected one canonical, unprivileged test port");
        int port = Integer.parseInt(args[0]);
        if (port < 1024 || port > 65535)
            throw new IllegalArgumentException("Test port is outside its supported bounds");
        if (MinecraftServer.PROTOCOL_VERSION != 776)
            throw new IllegalStateException("Fixture must use Java 26.2 protocol 776");

        var server = MinecraftServer.init(new Auth.Offline());
        var stopping = new AtomicBoolean();
        Runnable stop = () -> {
            if (stopping.compareAndSet(false, true)) MinecraftServer.stopCleanly();
        };
        Runtime.getRuntime().addShutdownHook(new Thread(stop, "interop-stop"));
        try {
            var world = MinecraftServer.getInstanceManager().createInstanceContainer(ChunkLoader.noop());
            world.setChunkSupplier(LightingChunk::new);
            world.viewDistance(2);
            world.enableAutoChunkLoad(false);
            world.loadChunk(0, 0).orTimeout(10, TimeUnit.SECONDS).join();
            for (int x = 0; x < 16; x++) {
                for (int z = 0; z < 16; z++) world.setBlock(x, 0, z, Block.STONE, false);
            }
            for (int x = 5; x <= 10; x++) {
                world.setBlock(x, 1, 8, Block.DIRT, false);
                world.setBlock(x, 2, 8, Block.STONE, false);
            }
            var events = MinecraftServer.getGlobalEventHandler();
            events.addListener(AsyncPlayerPreLoginEvent.class, event -> {
                var identity = event.getGameProfile();
                if (!FIXTURE.equals(identity.name()) || !UUID_FIXTURE.equals(identity.uuid()))
                    event.getConnection().disconnect();
            });
            events.addListener(AsyncPlayerConfigurationEvent.class, event -> {
                event.setSpawningInstance(world);
                var player = event.getPlayer();
                player.setRespawnPoint(new Pos(8.5, 1.0, 12.5, 180, 0));
                player.setGameMode(GameMode.ADVENTURE);
            });

            var local = InetAddress.getByAddress(new byte[] {127, 0, 0, 1});
            server.start(new InetSocketAddress(local, port));
            System.out.println("Minestom fixture listening on 127.0.0.1:" + port);
            new CountDownLatch(1).await(12, TimeUnit.MINUTES);
        } finally {
            stop.run();
        }
    }
}
