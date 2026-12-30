//! Choose playable binaries without losing the exact target of a saved install.
use super::{
    Api, Candidate, Detection, HashMap, HashSet, Inventory, LazyLock, Path, Pe, RULES, Regex,
    VecDeque, basename, directory, fs, parent, renderer, resolve,
};
use std::cmp::Reverse;

pub(super) fn role(path: &Path) -> i32 {
    static ROLE: LazyLock<Vec<(Regex, i32)>> = LazyLock::new(|| {
        [
            (r"(?:^|[\\/])singleplayer(?:[\\/]|$)", 4),
            (r"sp(?:[_-][^\\/]*)?\.exe$", 2),
            (r"(?:^|[\\/])(?:multiplayer|online)(?:[\\/]|$)", -4),
            (r"mp(?:[_-][^\\/]*)?\.exe$", -2),
            (r"(?:^|[\\/])(?:[a-z0-9]{2,}med|(?:[a-z0-9_-]*[_-])?editor|(?:map|world|level|mission)edit(?:or)?)\.exe$", -5),
            (r"[_-](?:org|orig|original|backup|bak|unpacked)\.exe$", -6),
        ].into_iter().map(|(s, score)| (Regex::new(s).unwrap(), score)).collect()
    });
    let rel = path.to_string_lossy().to_lowercase();
    ROLE.iter()
        .filter(|(pattern, _)| pattern.is_match(&rel))
        .map(|(_, score)| score)
        .sum()
}

impl Candidate {
    fn build(&self) -> (&Path, u32) {
        (parent(&self.path), self.bits)
    }

    fn branch(&self) -> String {
        parent(&self.rel)
            .iter()
            .next()
            .map_or_else(|| ".".into(), |v| v.to_string_lossy().to_lowercase())
    }
}

impl Inventory {
    pub(super) fn rank(&mut self) {
        self.pbz_layout();
        self.candidates.sort_by_key(|exe| {
            (
                Reverse(exe.emulator.is_some()),
                Reverse(exe.declared),
                Reverse(exe.api == Some(Api::Dx12)),
                Reverse(exe.role),
                exe.depth,
                Reverse(exe.size),
            )
        });
        // Keep real variants, even for the same filename. Hide exact copies
        // and keep at most two sizes of one renderer/architecture.
        let mut variants = HashMap::new();
        for exe in std::mem::take(&mut self.candidates) {
            let variant = (exe.name.to_lowercase(), exe.bits, exe.api);
            let sizes = variants.entry(variant).or_insert_with(Vec::new);
            if sizes.len() >= 2 || sizes.contains(&exe.size) {
                self.hidden.push(exe);
            } else {
                sizes.push(exe.size);
                self.candidates.push(exe);
            }
        }
        if !self.silent.is_empty() {
            self.beside();
            self.offer_silent();
        }
    }

    fn pbz_layout(&mut self) {
        if !basename(&self.root).eq_ignore_ascii_case("pbz") || !self.root.join("Engine").is_dir() {
            return;
        }
        let renderer = |exe: &Candidate| {
            exe.bits == 64
                && exe
                    .rel
                    .as_os_str()
                    .eq_ignore_ascii_case(r"Platform\Steam\PBZ.exe")
        };
        if !self.candidates.iter().any(renderer) {
            let Some(index) = self.silent.iter().position(renderer) else {
                return;
            };
            let mut exe = self.silent.remove(index);
            exe.via = "pbz-layout".into();
            self.candidates.push(exe);
        }
        for list in [&mut self.candidates, &mut self.silent] {
            list.retain(|exe| !exe.rel.as_os_str().eq_ignore_ascii_case(r"Steam\PBZ.exe"));
        }
    }

    /// A renderer DLL can identify one unclassified EXE in its own folder
    /// with matching architecture. Keep discovery order for equal scores.
    fn beside(&mut self) {
        let classified: HashSet<_> = self
            .candidates
            .iter()
            .chain(&self.hidden)
            .map(Candidate::build)
            .collect();
        let mut indices = HashMap::new();
        let mut groups = Vec::new();
        for exe in &self.silent {
            if classified.contains(&exe.build()) {
                continue;
            }
            let dir = parent(&exe.path);
            let index = *indices.entry(dir).or_insert_with(|| {
                groups.push((dir, Vec::new()));
                groups.len() - 1
            });
            groups[index].1.push(exe);
        }
        let mut budget = 60;
        let mut matches = Vec::new();
        for (dir, group) in groups {
            if budget == 0 {
                break;
            }
            let Some(summary) = self.summaries.get(dir) else {
                continue;
            };
            let names: Vec<_> = group.iter().map(|exe| exe.name.as_str()).collect();
            let mut best = HashMap::<u32, &Candidate>::new();
            for exe in group {
                let previous = best.entry(exe.bits).or_insert(exe);
                if (exe.role, exe.size) > (previous.role, previous.size) {
                    *previous = exe;
                }
            }
            let mut slots = HashMap::new();
            for name in &summary.dlls {
                if budget == 0 {
                    break;
                }
                if renderer::excluded(name) || renderer::unsupported(name) {
                    continue;
                }
                budget -= 1;
                let file = dir.join(name);
                let Ok(Some(mut pe)) = Pe::open(&file) else {
                    continue;
                };
                let Some(bits) = pe.bitness(true, false) else {
                    continue;
                };
                let Some(&exe) = best.get(&bits) else {
                    continue;
                };
                let (Some(api), imported) = renderer::evidence(
                    &file,
                    &mut pe,
                    &mut self.cache,
                    name.eq_ignore_ascii_case("unityplayer.dll"),
                ) else {
                    continue;
                };
                let size = fs::metadata(&file).map_or(0, |meta| meta.len());
                let score = renderer::score(name, api, imported, size, &names);
                let found = Detection::new(api, format!("renderer-module:{name}"));
                let index = *slots.entry(bits).or_insert_with(|| {
                    matches.push((score, exe, found.clone(), &summary.dlls));
                    matches.len() - 1
                });
                if score > matches[index].0 {
                    matches[index] = (score, exe, found, &summary.dlls);
                }
            }
        }
        matches.sort_by_key(|m| Reverse(m.0));
        for (_, exe, found, dlls) in matches {
            let mut candidate = exe.clone();
            candidate.apply(found, dlls, &mut self.cache);
            self.candidates.push(candidate);
        }
    }

    /// Offer protected binaries only if another binary or feature
    /// establishes this as a game. Avoid promoting unrelated tools.
    fn offer_silent(&mut self) {
        static SHIPPING: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"-(?:win(?:32|64)-)?shipping\.exe$").unwrap());
        let bits: HashSet<_> = self.silent.iter().map(|exe| exe.bits).collect();
        let bins: HashSet<_> = self
            .runtimes
            .iter()
            .filter_map(|item| {
                let n = item.bitness?;
                (bits.contains(&n) && item.evidence_for_silent_exe())
                    .then_some((parent(&item.path), n))
            })
            .collect();
        if self.candidates.is_empty() && bins.is_empty() {
            return;
        }
        let classified: HashSet<_> = self
            .candidates
            .iter()
            .chain(&self.hidden)
            .map(|exe| &exe.path)
            .collect();
        let branches: HashSet<_> = self.candidates.iter().map(Candidate::branch).collect();
        let names: HashSet<_> = self
            .candidates
            .iter()
            .map(|exe| exe.name.to_lowercase())
            .collect();
        let mut variants = HashSet::new();
        let mut offered = Vec::new();
        let mut hidden = Vec::new();
        self.silent.sort_by_key(|exe| {
            (
                Reverse(exe.role),
                Reverse(bins.contains(&exe.build())),
                exe.depth,
                Reverse(exe.size),
            )
        });
        for exe in std::mem::take(&mut self.silent) {
            if classified.contains(&exe.path) {
                continue;
            }
            let name = exe.name.to_lowercase();
            let branch = exe.branch();
            let unrelated = !branches.is_empty()
                && !branches.contains(".")
                && branch != "."
                && !branches.contains(&branch)
                && !names.contains(&name)
                && !bins.contains(&exe.build())
                && !SHIPPING.is_match(&name);
            if unrelated || offered.len() >= 8 || !variants.insert((name, exe.bits)) {
                hidden.push(exe);
            } else {
                offered.push(exe);
            }
        }
        self.candidates.extend(offered);
        self.hidden.extend(hidden);
    }

    pub(super) fn empty_reason(&mut self, xbox: bool) -> &'static str {
        if xbox
            || resolve(&self.root)
                .iter()
                .any(|s| s.eq_ignore_ascii_case("WindowsApps"))
        {
            return "xbox-protected";
        }
        let top = self.summaries.get(&self.root);
        if top.is_some_and(|summary| summary.packed) {
            return "installer";
        }
        if !top.is_some_and(|summary| summary.exe) {
            return "no-exe";
        }
        // Source 2 is deliberately not offered, but its module still explains
        // why a folder holding a game has no candidate in the picker.
        let mut budget = 60;
        let mut queue = VecDeque::from([(self.root.clone(), 0)]);
        while let Some((dir, depth)) = queue.pop_front() {
            let Ok(entries) = directory::game_entries(&dir) else {
                continue;
            };
            for name in entries.files {
                if !name.to_ascii_lowercase().ends_with(".dll") || renderer::excluded(&name) {
                    continue;
                }
                budget -= 1;
                let path = dir.join(name);
                if let Ok(Some(mut pe)) = Pe::open(&path)
                    && pe.bitness(true, false).is_some()
                    && renderer::evidence(&path, &mut pe, &mut self.cache, false)
                        .0
                        .is_some()
                {
                    return "renderer-in-dll";
                }
                if budget == 0 {
                    return "no-graphics-exe";
                }
            }
            if depth < 4 {
                for child in entries.folders {
                    if !RULES.skip.contains(&child.to_lowercase()) {
                        queue.push_back((dir.join(child), depth + 1));
                    }
                }
            }
        }
        "no-graphics-exe"
    }
}
