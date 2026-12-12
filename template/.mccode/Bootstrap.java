import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.DigestInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.time.Duration;
import java.util.HexFormat;
import java.util.Properties;
import java.util.concurrent.TimeUnit;

/** Stdout belongs to the MCP channel, so every diagnostic goes to stderr. */
public class Bootstrap {
    private static final Path LOCK = Path.of(".mccode", "mccode.lock");
    private static final String DEFAULT_REPO = "MitosV/McCode";
    private static final String OS = System.getProperty("os.name", "").toLowerCase();
    private static final String ARCH = System.getProperty("os.arch", "").toLowerCase();
    private static final boolean WINDOWS = OS.contains("win");
    private static final String EXE = WINDOWS ? "mccode.exe" : "mccode";

    public static void main(String[] args) {
        try {
            var override = System.getenv("MCCODE_BIN");
            if (override != null && !override.isBlank()) {
                run(Path.of(override), args);
                return;
            }
            var lock = loadLock();
            var version = lock.getProperty("version", "").trim();
            if (version.isEmpty()) {
                throw new Failure("no version in " + LOCK + ": restore the lock file or set MCCODE_BIN");
            }
            var asset = asset();
            var onPath = findOnPath();
            if (onPath != null) {
                var found = versionOf(onPath);
                if (found.equals(version)) {
                    run(onPath, args);
                    return;
                }
                System.err.println("mccode bootstrap: " + onPath + " is version " + found + ", not " + version
                        + ": using the release binary instead");
            }
            var cached = cacheDir().resolve("mccode").resolve("bin").resolve(version).resolve(asset);
            if (!Files.isRegularFile(cached)) {
                download(lock, version, asset, cached);
            }
            run(cached, args);
        } catch (Failure e) {
            System.err.println("mccode bootstrap: " + e.getMessage());
            System.exit(1);
        } catch (Exception e) {
            System.err.println("mccode bootstrap: " + e + ": set MCCODE_BIN to a working mccode executable");
            System.exit(1);
        }
    }

    private static void run(Path binary, String[] args) throws IOException, InterruptedException {
        var command = new String[args.length + 1];
        command[0] = binary.toString();
        System.arraycopy(args, 0, command, 1, args.length);
        System.exit(new ProcessBuilder(command).inheritIO().start().waitFor());
    }

    private static Properties loadLock() {
        var lock = new Properties();
        try (var in = Files.newInputStream(LOCK)) {
            lock.load(in);
        } catch (IOException e) {
            throw new Failure("cannot read " + LOCK + ": run from the project root or set MCCODE_BIN");
        }
        return lock;
    }

    private static String asset() {
        var x64 = ARCH.equals("amd64") || ARCH.equals("x86_64");
        var arm64 = ARCH.equals("aarch64") || ARCH.equals("arm64");
        var triple = OS.contains("linux") ? (x64 ? "x86_64-unknown-linux-gnu" : arm64 ? "aarch64-unknown-linux-gnu" : null)
                : OS.contains("mac") ? (x64 ? "x86_64-apple-darwin" : arm64 ? "aarch64-apple-darwin" : null)
                : WINDOWS && x64 ? "x86_64-pc-windows-msvc.exe" : null;
        if (triple == null) {
            throw new Failure("no mccode release for " + OS + "/" + ARCH + ": set MCCODE_BIN to a mccode executable");
        }
        return "mccode-" + triple;
    }

    private static Path cacheDir() {
        var home = Path.of(System.getProperty("user.home"));
        if (WINDOWS) {
            return Path.of(env("LOCALAPPDATA", home.resolve("AppData").resolve("Local").toString()));
        }
        if (OS.contains("mac")) {
            return home.resolve("Library").resolve("Caches");
        }
        return Path.of(env("XDG_CACHE_HOME", home.resolve(".cache").toString()));
    }

    private static Path findOnPath() {
        var path = System.getenv("PATH");
        if (path == null) {
            return null;
        }
        for (var dir : path.split(File.pathSeparator)) {
            var candidate = Path.of(dir, EXE);
            if (!dir.isBlank() && Files.isRegularFile(candidate) && Files.isExecutable(candidate)) {
                return candidate;
            }
        }
        return null;
    }

    private static String versionOf(Path binary) {
        try {
            var process = new ProcessBuilder(binary.toString(), "--version").redirectErrorStream(true).start();
            if (!process.waitFor(10, TimeUnit.SECONDS)) {
                process.destroyForcibly();
                return "";
            }
            var words = new String(process.getInputStream().readAllBytes()).trim().split("\\s+");
            return words[words.length - 1];
        } catch (IOException e) {
            return "";
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return "";
        }
    }

    private static void download(Properties lock, String version, String asset, Path target) throws IOException, InterruptedException {
        var expected = lock.getProperty("sha256." + asset, "").trim();
        if (expected.isEmpty()) {
            throw new Failure("no sha256." + asset + " in " + LOCK
                    + ": take the lock file published with the release or set MCCODE_BIN");
        }
        var locked = lock.getProperty("repo", "").trim();
        var url = "https://github.com/" + env("MCCODE_REPO", locked.isEmpty() ? DEFAULT_REPO : locked)
                + "/releases/download/v" + version + "/" + asset;
        Files.createDirectories(target.getParent());
        var partial = Files.createTempFile(target.getParent(), asset + ".", ".part");
        try {
            var client = HttpClient.newBuilder()
                    .followRedirects(HttpClient.Redirect.NORMAL)
                    .connectTimeout(Duration.ofSeconds(30))
                    .build();
            var request = HttpRequest.newBuilder(URI.create(url)).timeout(Duration.ofMinutes(10)).build();
            var response = client.send(request, HttpResponse.BodyHandlers.ofFile(partial));
            if (response.statusCode() != 200) {
                throw new Failure("downloading " + url + " returned HTTP " + response.statusCode()
                        + ": check that the release exists or set MCCODE_BIN");
            }
            var actual = sha256(partial);
            if (!actual.equalsIgnoreCase(expected)) {
                throw new Failure("sha256 mismatch for " + asset + ": expected " + expected + ", got " + actual
                        + ": the download was deleted, set MCCODE_BIN to a binary you trust");
            }
            partial.toFile().setExecutable(true);
            Files.move(partial, target, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
        } finally {
            Files.deleteIfExists(partial);
        }
    }

    private static String sha256(Path file) throws IOException {
        try {
            var digest = MessageDigest.getInstance("SHA-256");
            try (var in = new DigestInputStream(Files.newInputStream(file), digest)) {
                in.transferTo(OutputStream.nullOutputStream());
            }
            return HexFormat.of().formatHex(digest.digest());
        } catch (NoSuchAlgorithmException e) {
            throw new Failure("this JDK has no SHA-256: set MCCODE_BIN to a mccode executable");
        }
    }

    private static String env(String key, String fallback) {
        var value = System.getenv(key);
        return value == null || value.isBlank() ? fallback : value.trim();
    }

    private static final class Failure extends RuntimeException {
        Failure(String message) {
            super(message);
        }
    }
}
