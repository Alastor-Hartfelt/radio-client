import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import net.minestom.server.Auth;
import net.minestom.server.MinecraftServer;
import net.minestom.server.coordinate.Pos;
import net.minestom.server.entity.GameMode;
import net.minestom.server.entity.Player;
import net.minestom.server.event.inventory.CreativeInventoryActionEvent;
import net.minestom.server.event.inventory.InventoryPreClickEvent;
import net.minestom.server.event.player.AsyncPlayerConfigurationEvent;
import net.minestom.server.event.player.AsyncPlayerPreLoginEvent;
import net.minestom.server.event.player.PlayerBlockBreakEvent;
import net.minestom.server.event.player.PlayerBlockPlaceEvent;
import net.minestom.server.event.player.PlayerLoadedEvent;
import net.minestom.server.event.player.PlayerMoveEvent;
import net.minestom.server.instance.ChunkLoader;
import net.minestom.server.instance.Instance;
import net.minestom.server.instance.LightingChunk;
import net.minestom.server.instance.block.Block;
import net.minestom.server.instance.block.BlockFace;
import net.minestom.server.network.player.PlayerConnection;
import net.minestom.server.world.DimensionType;

/** Disposable independent loopback target for a single Radio Wisp probe. */
public final class MinestomInterop {
    private static final String FIXTURE = "RadioFixture";
    private static final UUID UUID_FIXTURE =
            UUID.fromString("52616469-6f00-4000-8000-000000000001");

    // The proxy advertises the ordinary offline UUID for the same dedicated
    // synthetic username; keep the independent Wisp fixture identity intact.
    private static final UUID UUID_DIRECT_FIXTURE =
            UUID.fromString("0292787d-86c4-3f7a-9c35-507d3cc7457a");
    private static final String DIRECT_READ_ONLY = "--direct-read-only-test";
    private static final String DIRECT_ONE_SHOT = "--direct-one-shot-creative-test";
    private static final String ONE_SHOT = "--one-shot-creative-test";
    private static final int TARGET_X = 8, TARGET_Y = 1, TARGET_Z = 8;

    private static boolean directOneShotPose(Pos position) {
        return Math.abs(position.x() - 8.5) <= 0.18
                && Math.abs(position.y() - 1.0) <= 0.02
                && position.z() >= 11.2 && position.z() <= 11.9
                && Math.abs(Math.IEEEremainder(position.yaw() - 180, 360)) <= 1
                && Math.abs(position.pitch() - 22) <= 1;
    }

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

    private static final String ROUND_TRIP = "--dimension-round-trip-test";
    private static final Pos TRANSFER_SPAWN = new Pos(8.5, 1.0, 12.5, 180, 0);

    private static boolean crossedTransferGoal(Pos pos) {
        return pos.x() >= 7 && pos.x() <= 10 && Math.abs(pos.y() - 1) < 0.01
                && pos.z() >= 9.4 && pos.z() <= 11.8;
    }

    private static void failTransfer(AtomicInteger stage, int inFlight) {
        if (stage.compareAndSet(inFlight, -1))
            System.out.println("MIN_INTEROP_DIMENSION_ROUND_TRIP_FAILED");
    }

    private static void queueTransfer(AtomicInteger stage, int inFlight, int awaitingLoad,
                                      AtomicReference<Player> owner, Player player,
                                      Instance from, Instance to, String marker) {
        MinecraftServer.getSchedulerManager().scheduleNextTick(() -> {
            if (stage.get() != inFlight || owner.get() != player
                    || !player.getPlayerConnection().isOnline() || player.getInstance() != from
                    || !crossedTransferGoal(player.getPosition())) {
                failTransfer(stage, inFlight);
                return;
            }
            try {
                player.setInstance(to, TRANSFER_SPAWN).whenComplete((ignored, error) -> {
                    if (error == null && player.getInstance() == to) {
                        if (stage.compareAndSet(inFlight, awaitingLoad)) System.out.println(marker);
                    } else {
                        failTransfer(stage, inFlight);
                    }
                });
            } catch (RuntimeException ignored) {
                failTransfer(stage, inFlight);
            }
        });
    }

    private static void installRoundTrip(Instance overworld, Instance nether) {
        // 0/3/6 await PlayerLoaded, 1/4 await movement, 2/5 are in flight, 7 is done.
        var stage = new AtomicInteger();
        var owner = new AtomicReference<Player>();
        var events = MinecraftServer.getGlobalEventHandler();
        events.addListener(PlayerLoadedEvent.class, event -> {
            Player player = event.getPlayer();
            if (!UUID_FIXTURE.equals(player.getUuid()) || !FIXTURE.equals(player.getUsername())
                    || player.getGameMode() != GameMode.ADVENTURE) return;
            Instance current = player.getInstance();
            if (stage.get() == 0 && current == overworld) owner.compareAndSet(null, player);
            if (owner.get() != player) return;
            if (current == overworld && stage.compareAndSet(0, 1)) {
                System.out.println("MIN_INTEROP_INITIAL_OVERWORLD_LOADED");
            } else if (current == nether && stage.compareAndSet(3, 4)) {
                System.out.println("MIN_INTEROP_NETHER_LOADED");
            } else if (current == overworld && stage.compareAndSet(6, 7)) {
                System.out.println("MIN_INTEROP_DIMENSION_ROUND_TRIP_OK");
            }
        });
        events.addListener(PlayerMoveEvent.class, event -> {
            Player player = event.getPlayer();
            if (event.isCancelled() || owner.get() != player || !event.isOnGround()
                    || !crossedTransferGoal(event.getNewPosition())) return;
            if (player.getInstance() == overworld && stage.compareAndSet(1, 2)) {
                queueTransfer(stage, 2, 3, owner, player, overworld, nether,
                        "MIN_INTEROP_TRANSFER_NETHER");
            } else if (player.getInstance() == nether && stage.compareAndSet(4, 5)) {
                queueTransfer(stage, 5, 6, owner, player, nether, overworld,
                        "MIN_INTEROP_TRANSFER_OVERWORLD");
            }
        });
    }

    public static void main(String[] args) throws Exception {
        boolean oneShot = args.length == 2 && ONE_SHOT.equals(args[1]);
        boolean roundTrip = args.length == 2 && ROUND_TRIP.equals(args[1]);
        boolean directReadOnly = args.length == 2 && DIRECT_READ_ONLY.equals(args[1]);
        boolean directOneShot = args.length == 2 && DIRECT_ONE_SHOT.equals(args[1]);
        boolean creativeTest = oneShot || directOneShot;
        if ((!creativeTest && !roundTrip && !directReadOnly && args.length != 1)
                || !args[0].matches("[1-9][0-9]{3,4}"))
            throw new IllegalArgumentException(
                    "Expected PORT [--one-shot-creative-test | --dimension-round-trip-test | --direct-read-only-test | --direct-one-shot-creative-test]");
        UUID identityForRun = (directReadOnly || directOneShot) ? UUID_DIRECT_FIXTURE : UUID_FIXTURE;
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
            var local = InetAddress.getByAddress(new byte[] {127, 0, 0, 1});
            var directOwner = new AtomicReference<PlayerConnection>();
            var world = MinecraftServer.getInstanceManager().createInstanceContainer(ChunkLoader.noop());
            world.setChunkSupplier(LightingChunk::new);
            world.viewDistance(2);
            world.enableAutoChunkLoad(false);
            world.loadChunk(0, 0).orTimeout(10, TimeUnit.SECONDS).join();
            for (int x = 0; x < 16; x++) {
                for (int z = 0; z < 16; z++) world.setBlock(x, 0, z, Block.STONE, false);
            }
            for (int x = 5; x <= 10; x++) {
                if (creativeTest && x == TARGET_X) {
                    world.setBlock(TARGET_X, TARGET_Y, TARGET_Z, Block.STONE, false);
                    continue;
                }
                world.setBlock(x, 1, 8, Block.DIRT, false);
                world.setBlock(x, 2, 8, Block.STONE, false);
            }
            if (roundTrip) {
                var nether = MinecraftServer.getInstanceManager()
                        .createInstanceContainer(DimensionType.THE_NETHER, ChunkLoader.noop());
                nether.setChunkSupplier(LightingChunk::new);
                nether.viewDistance(2);
                nether.enableAutoChunkLoad(false);
                nether.loadChunk(0, 0).orTimeout(10, TimeUnit.SECONDS).join();
                for (int x = 0; x < 16; x++) {
                    for (int z = 0; z < 16; z++) nether.setBlock(x, 0, z, Block.NETHERRACK, false);
                }
                for (int x = 5; x <= 10; x++) {
                    nether.setBlock(x, 1, 8, Block.BASALT, false);
                    nether.setBlock(x, 2, 8, Block.BASALT, false);
                }
                installRoundTrip(world, nether);
            }
            var events = MinecraftServer.getGlobalEventHandler();
            events.addListener(AsyncPlayerPreLoginEvent.class, event -> {
                var identity = event.getGameProfile();
                var connection = event.getConnection();
                if (!FIXTURE.equals(identity.name()) || !identityForRun.equals(identity.uuid())) {
                    connection.disconnect();
                    return;
                }
                // This is an admission check for the separately isolated fixture,
                // not public authentication. A Direct mutation run is never rearmed.
                if (directOneShot && (!(connection.getRemoteAddress() instanceof InetSocketAddress peer)
                        || !local.equals(peer.getAddress())
                        || !directOwner.compareAndSet(null, connection))) {
                    connection.disconnect();
                }
            });
            events.addListener(AsyncPlayerConfigurationEvent.class, event -> {
                event.setSpawningInstance(world);
                var player = event.getPlayer();
                player.setRespawnPoint(new Pos(8.5, 1.0, 12.5, 180, creativeTest ? 22 : 0));
                player.setGameMode(creativeTest ? GameMode.CREATIVE : GameMode.ADVENTURE);
            });

            if (creativeTest || roundTrip || directReadOnly) {
                events.addListener(PlayerBlockPlaceEvent.class, event -> event.setCancelled(true));
                events.addListener(InventoryPreClickEvent.class, event -> event.setCancelled(true));
                events.addListener(CreativeInventoryActionEvent.class, event -> event.setCancelled(true));
            }
            if (roundTrip || directReadOnly) events.addListener(PlayerBlockBreakEvent.class, event -> event.setCancelled(true));
            if (creativeTest) {
                var spent = new AtomicBoolean();
                events.addListener(PlayerBlockBreakEvent.class, event -> {
                    var player = event.getPlayer();
                    var block = event.getBlockPosition();
                    boolean allowed = !event.isCancelled()
                            && event.getInstance() == world
                            && identityForRun.equals(player.getUuid())
                            && FIXTURE.equals(player.getUsername())
                            && player.getGameMode() == GameMode.CREATIVE
                            && event.getBlockFace() == BlockFace.SOUTH
                            && block.blockX() == TARGET_X && block.blockY() == TARGET_Y
                            && block.blockZ() == TARGET_Z
                            && event.getBlock().stateId() == Block.STONE.stateId()
                            && (!directOneShot || (directOwner.get() == player.getPlayerConnection()
                                    && directOneShotPose(player.getPosition())))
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

            server.start(new InetSocketAddress(local, port));
            System.out.println("Minestom fixture listening on 127.0.0.1:" + port);
            new CountDownLatch(1).await(12, TimeUnit.MINUTES);
        } finally {
            stop.run();
        }
    }
}
