// Build the same image encoder and decoder as the GPU engine for computers without CUDA or Metal.
import { copyFileSync, existsSync, mkdirSync, readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join, resolve } from "node:path";

const revision = "d7fe2c6fa01ea39bb19787a8aa705cb8354b9ba2";
const checksum = "50c5976944e8dad966d565d6558abce93b24a4dc5e7f3e80684a92101ea3dde1";
const target = resolve(import.meta.dir, "../target");
const cache = join(target, "xync-cpu", revision);
const source = join(cache, "source");
const build = join(cache, "build");
const bundle = join(target, "release", "cpu-engine");
const archive = join(cache, "source.tar.gz");
const executable = process.platform === "win32" ? "llama-server.exe" : "llama-server";

function run(args: string[]) {
  const result = Bun.spawnSync(args, { stdout: "inherit", stderr: "inherit" });
  if (result.exitCode !== 0) throw new Error(args[0] + " failed with exit code " + result.exitCode);
}

mkdirSync(source, { recursive: true });
if (!existsSync(archive) || new Bun.CryptoHasher("sha256").update(readFileSync(archive)).digest("hex") !== checksum) {
  run(["curl", "--fail", "--location", "--retry", "3", "-o", archive, "https://codeload.github.com/NairoDorian/llama.cpp/tar.gz/" + revision]);
}
if (new Bun.CryptoHasher("sha256").update(readFileSync(archive)).digest("hex") !== checksum) throw new Error("CPU engine source checksum mismatch");
if (!existsSync(join(source, ".extracted"))) {
  run(["tar", "-xf", archive, "--strip-components=1", "-C", source]);
  await Bun.write(join(source, ".extracted"), revision);
}
run(["cmake", "-S", source, "-B", build, "-DCMAKE_BUILD_TYPE=Release",
  "-DLLAMA_BUILD_COMMIT=" + revision.slice(0, 7), "-DLLAMA_BUILD_NUMBER=1",
  "-DBUILD_SHARED_LIBS=OFF", "-DGGML_NATIVE=OFF", "-DGGML_METAL=OFF", "-DGGML_CUDA=OFF",
  "-DGGML_OPENMP=OFF", "-DLLAMA_OPENSSL=OFF", "-DLLAMA_BUILD_UI=OFF",
  "-DLLAMA_BUILD_TESTS=OFF", "-DLLAMA_BUILD_EXAMPLES=OFF", "-DLLAMA_BUILD_APP=OFF",
  "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded", "-DCMAKE_POLICY_DEFAULT_CMP0091=NEW"]);
run(["cmake", "--build", build, "--config", "Release", "--target", "llama-server", "--parallel", String(Math.min(8, availableParallelism()))]);
const binary = [join(build, "bin", executable), join(build, "bin/Release", executable)].find(existsSync);
if (!binary) throw new Error("The CPU engine executable is missing after compilation");
mkdirSync(bundle, { recursive: true });
copyFileSync(binary, join(bundle, executable));
copyFileSync(join(source, "LICENSE"), join(bundle, "LICENSE.txt"));
for (const [file, name] of [
  ["licenses/LICENSE-jsonhpp", "jsonhpp"], ["vendor/cpp-httplib/LICENSE", "httplib"],
  ["vendor/hash/rotate-bits/LICENSE.md", "rotate-bits"], ["vendor/hash/sha256/LICENSE", "sha256"],
  ["vendor/hash/xxhash/LICENSE", "xxhash"],
]) copyFileSync(join(source, file), join(bundle, "LICENSE-" + name + ".txt"));
