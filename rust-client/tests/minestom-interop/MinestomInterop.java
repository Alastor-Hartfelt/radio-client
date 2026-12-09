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
import net.minestom.server.event.inventory.CreativeInventoryActionEvent;
import net.minestom.server.event.inventory.InventoryPreClickEvent;
import net.minestom.server.event.player.AsyncPlayerConfigurationEvent;
import net.minestom.server.event.player.AsyncPlayerPreLoginEvent;
import net.minestom.server.event.player.PlayerBlockBreakEvent;
import net.minestom.server.event.player.PlayerBlockPlaceEvent;
import net.minestom.server.instance.ChunkLoader;
import net.minestom.server.instance.Instance;
import net.minestom.server.instance.LightingChunk;
import net.minestom.server.instance.block.Block;
import net.minestom.server.instance.block.BlockFace;

/** Disposable independent loopback target for a single Radio Wisp probe. */
public final class MinestomInterop {
    private static final String FIXTURE = "RadioFixture";
    private static final UUID UUID_FIXTURE =
            UUID.fromString("52616469-6f00-4000-8000-000000000001");

    private static final String ONE_SHOT = "--one-shot-creative-test";
    private static final int TARGET_X = 8, TARGET_Y = 1, TARGET_Z = 8;

    private static boolean verifyOneShotWorld(Instance world) {
        if (world.getChunks().size() != 1) return false;
        for (int y = -64; y < 320; y++) {
            for (int z = 0; z < 16; z++) {
                for (int x = 0; x < 16; x++) {
                    Block expected = Block.AIR;
                    if (y == 0) {
                        expected = Block.STONE;
                    } else if (z == TARGET_Z && x >= 5 && x <= 10 && x != TARGET_X) {
                        if (y == 1) expected = Block.DIRT;
                        if (y == 2) expected = Block.STONE;
                    }
                    if (world.getBlock(x, y, z).stateId() != expected.stateId()) return false;
                }
            }
        }
        return true;
    }

    public static void main(String[] args) throws Exception {
        boolean oneShot = args.length == 2 && ONE_SHOT.equals(args[1]);
        if ((!oneShot && args.length != 1) || !args[0].matches("[1-9][0-9]{3,4}"))
            throw new IllegalArgumentException("Expected PORT [--one-shot-creative-test]");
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
                if (oneShot && x == TARGET_X) {
                    world.setBlock(TARGET_X, TARGET_Y, TARGET_Z, Block.STONE, false);
                    continue;
                }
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
                player.setRespawnPoint(new Pos(8.5, 1.0, 12.5, 180, oneShot ? 22 : 0));
                player.setGameMode(oneShot ? GameMode.CREATIVE : GameMode.ADVENTURE);
            });

            if (oneShot) {
                var spent = new AtomicBoolean();
                events.addListener(PlayerBlockPlaceEvent.class, event -> event.setCancelled(true));
                events.addListener(InventoryPreClickEvent.class, event -> event.setCancelled(true));
                events.addListener(CreativeInventoryActionEvent.class, event -> event.setCancelled(true));
                events.addListener(PlayerBlockBreakEvent.class, event -> {
                    var player = event.getPlayer();
                    var block = event.getBlockPosition();
                    boolean allowed = !event.isCancelled()
                            && event.getInstance() == world
                            && UUID_FIXTURE.equals(player.getUuid())
                            && FIXTURE.equals(player.getUsername())
                            && player.getGameMode() == GameMode.CREATIVE
                            && event.getBlockFace() == BlockFace.SOUTH
                            && block.blockX() == TARGET_X && block.blockY() == TARGET_Y
                            && block.blockZ() == TARGET_Z
                            && event.getBlock().stateId() == Block.STONE.stateId()
                            && spent.compareAndSet(false, true);
                    if (!allowed) {
                        event.setCancelled(true);
                        return;
                    }
                    event.setResultBlock(Block.AIR);
                    MinecraftServer.getSchedulerManager().scheduleNextTick(() ->
                            System.out.println(verifyOneShotWorld(world)
                                    ? "MIN_INTEROP_ONE_SHOT_BLOCK_AIR_OK"
                                    : "MIN_INTEROP_ONE_SHOT_BLOCK_AIR_FAILED"));
                });
            }

            var local = InetAddress.getByAddress(new byte[] {127, 0, 0, 1});
            server.start(new InetSocketAddress(local, port));
            System.out.println("Minestom fixture listening on 127.0.0.1:" + port);
            new CountDownLatch(1).await(12, TimeUnit.MINUTES);
        } finally {
            stop.run();
        }
    }
}
