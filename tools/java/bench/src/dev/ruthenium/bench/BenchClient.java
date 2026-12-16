package dev.ruthenium.bench;

import java.io.IOException;
import java.io.Reader;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Properties;
import net.fabricmc.api.ClientModInitializer;

/** Starts the benchmark driver when cargo xtask bench asked for a scene. */
public final class BenchClient implements ClientModInitializer {
    @Override
    public void onInitializeClient() {
        readConfig();
        Bench.init();
    }

    /**
     * A client that another launcher starts (Lunar Client) cannot be given a run's properties on its
     * command line: {@code ruthenium.bench.config} names a file that holds them. No file, no run.
     */
    private static void readConfig() {
        String config = System.getProperty("ruthenium.bench.config");
        if (config == null || !Files.isRegularFile(Path.of(config))) {
            return;
        }
        Properties properties = new Properties();
        try (Reader reader = Files.newBufferedReader(Path.of(config))) {
            properties.load(reader);
        } catch (IOException e) {
            throw new IllegalStateException("reading " + config, e);
        }
        properties.forEach((key, value) -> System.setProperty((String) key, (String) value));
    }
}
