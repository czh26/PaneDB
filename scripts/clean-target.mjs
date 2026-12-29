#!/usr/bin/env node
/**
 * Prunes unused Cargo build artifacts in `target/` before builds without
 * invalidating the active incremental build cache.
 *
 * What it cleans safely:
 *   1. Unreachable/stale crate build hash directories under `target/<profile>/build/`
 *      (using exact mark-and-sweep reachability over Cargo's `fingerprint/*.json` graph).
 *   2. Leftover incomplete build directories and orphaned `*.rcgu.o` / `rustc*` / `rmeta*`
 *      temp files from interrupted compiles.
 *   3. Superseded incremental cache directories and old `s-*` session folders under
 *      `target/<profile>/incremental/`.
 *
 * Usage:
 *   node scripts/clean-target.mjs [--dry-run] [--keep-tests] [--quiet]
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

const args = new Set(process.argv.slice(2));
const dryRun = args.has("--dry-run");
const keepTests = args.has("--keep-tests");
const quiet = args.has("--quiet");

const MIN_TEMP_AGE_MS = 60_000; // Never touch temp/incomplete files modified in the last 60s
const RECENT_INCR_WINDOW_MS = 6 * 3600_000; // Keep at most 2 incremental hashes per crate only if 2nd was used recently
const nowMs = Date.now();

function formatBytes(bytes) {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function safeReaddir(dirPath) {
  try {
    return fs.readdirSync(dirPath, { withFileTypes: true });
  } catch {
    return [];
  }
}

function safeStat(filePath) {
  try {
    return fs.statSync(filePath);
  } catch {
    return null;
  }
}

function getTreeSize(targetPath) {
  const st = safeStat(targetPath);
  if (!st) return 0;
  if (!st.isDirectory()) return st.size;
  let total = 0;
  for (const ent of safeReaddir(targetPath)) {
    const child = path.join(targetPath, ent.name);
    if (ent.isDirectory()) total += getTreeSize(child);
    else {
      const cst = safeStat(child);
      if (cst) total += cst.size;
    }
  }
  return total;
}

function removePath(targetPath, stats) {
  const size = getTreeSize(targetPath);
  if (dryRun) {
    stats.removedCount += 1;
    stats.removedBytes += size;
    return true;
  }
  try {
    fs.rmSync(targetPath, { recursive: true, force: true });
    stats.removedCount += 1;
    stats.removedBytes += size;
    return true;
  } catch {
    // Locked by another process (e.g. rust-analyzer or running exe) — skip safely.
    stats.skippedLocked += 1;
    return false;
  }
}

/**
 * Cargo stores dependency fingerprint hashes in `fingerprint/*.json` as decimal u64,
 * while each unit's `fingerprint/<unit>` file stores the same u64 as 16-char little-endian hex.
 */
function u64DecToLeHex(u64Str) {
  let v = BigInt(u64Str);
  let hex = "";
  for (let i = 0; i < 8; i++) {
    hex += Number(v & 0xffn).toString(16).padStart(2, "0");
    v >>= 8n;
  }
  return hex;
}

function readWorkspaceCrateNames() {
  const rootTomlPath = path.join(repoRoot, "Cargo.toml");
  const names = new Set();
  if (!fs.existsSync(rootTomlPath)) return names;

  const rootToml = fs.readFileSync(rootTomlPath, "utf8");
  const membersMatch = rootToml.match(/members\s*=\s*\[([\s\S]*?)\]/);
  if (!membersMatch) return names;

  const memberRe = /"([^"]+)"/g;
  let m;
  while ((m = memberRe.exec(membersMatch[1])) !== null) {
    const memberTomlPath = path.join(repoRoot, m[1], "Cargo.toml");
    if (!fs.existsSync(memberTomlPath)) continue;
    const memberToml = fs.readFileSync(memberTomlPath, "utf8");
    const pkgBlock = memberToml.match(/\[package\]([\s\S]*?)(?:\n\[|$)/);
    if (!pkgBlock) continue;
    const nameMatch = pkgBlock[1].match(/^\s*name\s*=\s*"([^"]+)"/m);
    if (nameMatch) names.add(nameMatch[1]);
  }
  return names;
}

function findProfileDirs(targetDir) {
  const profiles = [];
  const checkCandidate = (dir) => {
    const hasBuild = fs.existsSync(path.join(dir, "build"));
    const hasIncr = fs.existsSync(path.join(dir, "incremental"));
    if (hasBuild || hasIncr) profiles.push(dir);
  };

  for (const ent of safeReaddir(targetDir)) {
    if (!ent.isDirectory()) continue;
    const p = path.join(targetDir, ent.name);
    if (ent.name === "debug" || ent.name === "release") {
      checkCandidate(p);
    } else if (!ent.name.startsWith(".") && ent.name !== "doc" && ent.name !== "tmp") {
      // Check target-triple directories like target/x86_64-pc-windows-msvc/{debug,release}
      for (const sub of ["debug", "release"]) {
        const subPath = path.join(p, sub);
        if (fs.existsSync(subPath)) checkCandidate(subPath);
      }
    }
  }
  return profiles;
}

function pruneBuildDir(profileDir, workspaceCrates, stats) {
  const buildDir = path.join(profileDir, "build");
  if (!fs.existsSync(buildDir)) return;

  const fpToUnits = new Map();
  const units = new Map();
  const incompleteDirs = [];

  for (const crateEnt of safeReaddir(buildDir)) {
    if (!crateEnt.isDirectory()) continue;
    const crateName = crateEnt.name;
    const crateDir = path.join(buildDir, crateName);

    for (const hashEnt of safeReaddir(crateDir)) {
      if (!hashEnt.isDirectory()) continue;
      const unitDir = path.join(crateDir, hashEnt.name);
      const fpDir = path.join(unitDir, "fingerprint");

      if (!fs.existsSync(fpDir)) {
        incompleteDirs.push(unitDir);
        continue;
      }

      const fpEntries = safeReaddir(fpDir);
      const jsonFiles = fpEntries.filter((e) => !e.isDirectory() && e.name.endsWith(".json"));
      if (jsonFiles.length === 0) {
        incompleteDirs.push(unitDir);
        continue;
      }

      const depFpHexes = [];
      const unitKeys = [];
      const ownFpHexes = [];
      let latestMtime = 0;

      for (const jf of jsonFiles) {
        const unitKey = jf.name.slice(0, -5);
        const jsonPath = path.join(fpDir, jf.name);
        const fpPath = path.join(fpDir, unitKey);
        const fpStat = safeStat(fpPath);
        const jsonStat = safeStat(jsonPath);
        if (!fpStat || !jsonStat) continue;

        let fpHex = "";
        try {
          fpHex = fs.readFileSync(fpPath, "utf8").trim();
        } catch {
          continue;
        }
        if (!/^[0-9a-f]{16}$/.test(fpHex)) continue;

        let rawJson = "";
        try {
          rawJson = fs.readFileSync(jsonPath, "utf8");
        } catch {
          continue;
        }

        // Parse 64-bit dependency fingerprint hashes via regex + BigInt to avoid Number precision loss
        const depsMatch = rawJson.match(/"deps":\[([\s\S]*?)\],"local"/);
        if (depsMatch) {
          const depRe = /\[\d+,"[^"]+",(?:true|false),(\d+)\]/g;
          let dm;
          while ((dm = depRe.exec(depsMatch[1])) !== null) {
            depFpHexes.push(u64DecToLeHex(dm[1]));
          }
        }

        unitKeys.push(unitKey);
        ownFpHexes.push(fpHex);
        latestMtime = Math.max(latestMtime, fpStat.mtimeMs, jsonStat.mtimeMs);
      }

      const invokedStat = safeStat(path.join(fpDir, "invoked.timestamp"));
      if (invokedStat) latestMtime = Math.max(latestMtime, invokedStat.mtimeMs);

      if (ownFpHexes.length === 0) {
        incompleteDirs.push(unitDir);
        continue;
      }

      const outDir = path.join(unitDir, "out");
      const outEntries = safeReaddir(outDir);
      const hasBuildArtifact = outEntries.some(
        (e) => !e.isDirectory() && /\.(rlib|exe|dll|lib|so|dylib)$/.test(e.name)
      );

      const primaryKey = unitKeys[0];
      const isTest = unitKeys.every((k) => k.startsWith("test-"));
      const isBuildScript = unitKeys.some(
        (k) => k.startsWith("build-script-") || k.startsWith("run-build-script-")
      );
      const mode = hasBuildArtifact || isBuildScript ? "build" : "check";

      const unitInfo = {
        unitDir,
        crateName,
        primaryKey,
        depFpHexes,
        mtime: latestMtime,
        isTest,
        mode,
      };
      units.set(unitDir, unitInfo);

      for (const fpHex of ownFpHexes) {
        if (!fpToUnits.has(fpHex)) fpToUnits.set(fpHex, []);
        fpToUnits.get(fpHex).push(unitDir);
      }
    }
  }

  // If no modern Cargo fingerprint units were found (e.g. legacy target layout), skip build/ GC safely
  if (units.size === 0) return;

  // Pick newest live roots for each workspace crate & unit kind (keeping both build and check/rmeta roots)
  const rootByGroup = new Map();
  for (const unit of units.values()) {
    if (!workspaceCrates.has(unit.crateName)) continue;
    if (unit.isTest && !keepTests) continue;
    const groupKey = `${unit.crateName}|${unit.primaryKey}|${unit.mode}`;
    const prev = rootByGroup.get(groupKey);
    if (!prev || unit.mtime > prev.mtime) {
      rootByGroup.set(groupKey, unit);
    }
  }

  if (rootByGroup.size === 0) return;

  // Mark-and-sweep BFS from live workspace roots
  const live = new Set();
  const queue = [];
  for (const root of rootByGroup.values()) {
    live.add(root.unitDir);
    queue.push(root);
  }

  let resolvedEdges = 0;
  let missingEdges = 0;
  while (queue.length > 0) {
    const cur = queue.shift();
    for (const depFp of cur.depFpHexes) {
      const targets = fpToUnits.get(depFp);
      if (!targets) {
        missingEdges += 1;
        continue;
      }
      resolvedEdges += 1;
      for (const targetDir of targets) {
        if (!live.has(targetDir)) {
          live.add(targetDir);
          queue.push(units.get(targetDir));
        }
      }
    }
  }

  // Safety rail: if Cargo ever changes fingerprint encoding, resolvedEdges would drop to 0 while missingEdges > 0
  if (missingEdges > 0 && resolvedEdges === 0) return;

  // 1. Delete dead/unreachable units
  for (const unit of units.values()) {
    if (live.has(unit.unitDir)) continue;
    if (nowMs - unit.mtime < MIN_TEMP_AGE_MS) continue;
    removePath(unit.unitDir, stats);
  }

  // 2. Delete stale incomplete unit directories (aborted compiles)
  for (const dir of incompleteDirs) {
    const st = safeStat(dir);
    if (!st || nowMs - st.mtimeMs < MIN_TEMP_AGE_MS) continue;
    removePath(dir, stats);
  }

  // 3. Clean orphaned rustc temp artifacts (`*.rcgu.o`, `rustc*`, `rmeta*`) inside live `out/` dirs
  for (const liveDir of live) {
    const outDir = path.join(liveDir, "out");
    for (const ent of safeReaddir(outDir)) {
      const isOrphanTemp =
        ent.name.endsWith(".rcgu.o") ||
        /^rustc[A-Za-z0-9]{6}$/.test(ent.name) ||
        /^rmeta[A-Za-z0-9]{6}$/.test(ent.name);
      if (!isOrphanTemp) continue;
      const p = path.join(outDir, ent.name);
      const st = safeStat(p);
      if (!st || nowMs - st.mtimeMs < MIN_TEMP_AGE_MS) continue;
      removePath(p, stats);
    }
  }

  // 4. Remove now-empty crate directories under build/
  for (const crateEnt of safeReaddir(buildDir)) {
    if (!crateEnt.isDirectory()) continue;
    const crateDir = path.join(buildDir, crateEnt.name);
    if (safeReaddir(crateDir).length === 0) {
      if (!dryRun) {
        try {
          fs.rmdirSync(crateDir);
        } catch {
          // ignore
        }
      }
    }
  }
}

function getIncrementalDirLatestMtime(dirPath) {
  const st = safeStat(dirPath);
  let latest = st ? st.mtimeMs : 0;
  for (const ent of safeReaddir(dirPath)) {
    const child = path.join(dirPath, ent.name);
    const cst = safeStat(child);
    if (cst && cst.mtimeMs > latest) latest = cst.mtimeMs;
  }
  return latest;
}

function pruneIncrementalDir(profileDir, stats) {
  const incrDir = path.join(profileDir, "incremental");
  if (!fs.existsSync(incrDir)) return;

  const byCrate = new Map();
  for (const ent of safeReaddir(incrDir)) {
    if (!ent.isDirectory()) continue;
    const dashIdx = ent.name.lastIndexOf("-");
    if (dashIdx <= 0) continue;
    const cratePrefix = ent.name.slice(0, dashIdx);
    const fullPath = path.join(incrDir, ent.name);
    const mtime = getIncrementalDirLatestMtime(fullPath);

    if (!byCrate.has(cratePrefix)) byCrate.set(cratePrefix, []);
    byCrate.get(cratePrefix).push({ fullPath, mtime });
  }

  for (const entries of byCrate.values()) {
    entries.sort((a, b) => b.mtime - a.mtime);

    // Always keep the newest incremental dir; keep a 2nd only if actively used very recently
    // (e.g. rust-analyzer check vs cargo build) and discard all older hashes.
    const keepCount =
      entries.length >= 2 && nowMs - entries[1].mtime < RECENT_INCR_WINDOW_MS ? 2 : 1;

    for (let i = keepCount; i < entries.length; i++) {
      if (nowMs - entries[i].mtime < MIN_TEMP_AGE_MS) continue;
      removePath(entries[i].fullPath, stats);
    }

    // Inside kept incremental dirs, prune old superseded `s-*` session folders
    for (let i = 0; i < Math.min(keepCount, entries.length); i++) {
      const dir = entries[i].fullPath;
      const sessions = safeReaddir(dir)
        .filter((e) => e.isDirectory() && e.name.startsWith("s-"))
        .map((e) => {
          const p = path.join(dir, e.name);
          const st = safeStat(p);
          return { name: e.name, fullPath: p, mtime: st ? st.mtimeMs : 0 };
        })
        .sort((a, b) => b.mtime - a.mtime);

      for (let s = 1; s < sessions.length; s++) {
        if (nowMs - sessions[s].mtime < MIN_TEMP_AGE_MS) continue;
        removePath(sessions[s].fullPath, stats);
        // Matching lock file is `s-<id1>-<id2>.lock`
        const lockPrefix = sessions[s].name.split("-").slice(0, 3).join("-") + ".lock";
        const lockPath = path.join(dir, lockPrefix);
        if (fs.existsSync(lockPath)) {
          removePath(lockPath, stats);
        }
      }
    }
  }
}

function main() {
  const targetDir = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(repoRoot, "target");

  if (!fs.existsSync(targetDir)) {
    if (!quiet) console.log("[clean-target] target 目录不存在，跳过清理。");
    return;
  }

  const workspaceCrates = readWorkspaceCrateNames();
  const profileDirs = findProfileDirs(targetDir);
  const stats = { removedCount: 0, removedBytes: 0, skippedLocked: 0 };

  for (const profileDir of profileDirs) {
    pruneBuildDir(profileDir, workspaceCrates, stats);
    pruneIncrementalDir(profileDir, stats);
  }

  if (quiet && stats.removedCount === 0) return;

  const prefix = dryRun ? "[clean-target][dry-run]" : "[clean-target]";
  if (stats.removedCount > 0) {
    console.log(
      `${prefix} 清理了 ${stats.removedCount} 项过期/临时编译产物，释放 ${formatBytes(stats.removedBytes)}`
    );
  } else {
    console.log(`${prefix} 无需清理，当前编译缓存均为最新。`);
  }
}

main();
