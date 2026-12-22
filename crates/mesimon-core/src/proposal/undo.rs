//! Undo of an applied proposal (T-1573 S5, D9): the pure half.
//!
//! An undo is another proposal, laid by the same [`plan`]. Each change Apply
//! wrote becomes the change that puts back what it replaced, and its base is
//! what Apply wrote. So `status` holds a target the person (or anything
//! else) moved since, exactly as it holds a proposal's: an undo never
//! clobbers an edit made after Apply.
//!
//! What the inverse puts back comes from the forward change's own base (the
//! state when the crown proposed, which Apply only writes over when it still
//! stood) and, where the base lacks the content, from the pre-image Apply
//! saved: a `CROWN.md`'s text, a removed tier's record, a removed column's
//! record and neighbours.

use super::*;

/// The inverse of an applied proposal, and what it cannot bring back.
#[derive(Debug, Clone, Default)]
pub struct Undo {
    pub proposal: Proposal,
    /// Effects of the Apply this undo does not restore, in words.
    pub lost: Vec<String>,
}

/// What change `i` replaces, read before Apply writes it (D9): a
/// `CROWN.md`'s rev and text, a tier's record (`null` where the board has
/// none of its own), a default's id, a column's whole record, its place and
/// its neighbours.
pub fn pre_image(p: &Proposal, i: usize, w: &World<'_>) -> Value {
    let (b, m) = (w.board, w.machine);
    let Some(c) = p.changes.get(i) else { return Value::Null };
    let column = |r: &ColRef| -> Value {
        let ColRef::Name(name) = r else { return Value::Null };
        let sorted = b.sorted_columns();
        let Some(order) = sorted.iter().position(|c| c.name == *name) else {
            return Value::Null;
        };
        let neighbour = |k: Option<usize>| {
            k.and_then(|k| sorted.get(k)).map_or(Value::Null, |c| Value::String(c.name.clone()))
        };
        serde_json::json!({
            "column": sorted[order],
            "order": order,
            "after": neighbour(order.checked_sub(1)),
            "before": neighbour(Some(order + 1)),
        })
    };
    match &c.op {
        Op::CrownDoc { scope, .. } => {
            let d = w.doc(*scope);
            serde_json::json!({
                "rev": d.rev.map_or_else(|| "absent".to_string(), rev_stamp),
                "bytes": d.bytes,
                "text": d.text,
            })
        }
        Op::TierField { scope, id, .. } | Op::RemoveTier { scope, id, .. } => layer(b, m, *scope)
            .iter()
            .find(|t| t.id == *id)
            .map_or(Value::Null, |t| serde_json::json!(t)),
        Op::DefaultTier { scope, .. } => serde_json::json!({
            "id": match scope {
                TierScope::Machine => m.default_tier.clone(),
                TierScope::Board => b.default_tier.clone(),
            },
            "provider": b.agent_provider,
        }),
        Op::RemoveHelper { id, .. } => b
            .helpers
            .iter()
            .position(|h| h.id == *id)
            .map_or(Value::Null, |at| serde_json::json!({ "helper": b.helpers[at], "at": at })),
        Op::NewTag { .. }
        | Op::UndoTag { .. }
        | Op::NewTier { .. }
        | Op::NewHelper { .. }
        | Op::HelperField { .. }
        | Op::NewColumn { .. } => Value::Null,
        Op::RenameColumn { col, .. }
        | Op::PlaceColumn { col, .. }
        | Op::Setting { col, .. }
        | Op::Target { col, .. }
        | Op::RemoveColumn { col } => column(col),
    }
}

/// What Apply leaves of change `i` that Undo must find unchanged before it
/// takes it away (T-1836): a column it makes, as `after` (the planned board)
/// has it, settings only, so a column the person edited since is never
/// removed with their edit. `Null` for every other change.
pub fn made_image(p: &Proposal, i: usize, after: &Board) -> Value {
    let Some(Change { op: Op::NewColumn { .. }, .. }) = p.changes.get(i) else {
        return Value::Null;
    };
    let Some(name) = live(p, &ColRef::Made(i), after) else { return Value::Null };
    after.column(&name).map_or(Value::Null, |c| serde_json::json!({ "made": c.settings }))
}

/// The inverse of the changes of `p` that Apply wrote (`written`, 0-based),
/// against `w`, the board as it is now. `pre` is each change's pre-image as
/// Apply saved it.
pub fn undo(
    hand: ulid::Ulid,
    p: &Proposal,
    written: &[usize],
    pre: &[(usize, Value)],
    w: &World<'_>,
) -> Undo {
    let wrote = |i: usize| written.contains(&i);
    let pre_of = |i: usize| pre.iter().find(|(c, _)| *c == i).map(|(_, v)| v);
    // The name a handle has after Apply: through the renames Apply wrote.
    let after = |r: &ColRef| -> Option<String> {
        let mut name = made_name(p, r)?;
        for (k, c) in p.changes.iter().enumerate() {
            if let Op::RenameColumn { col, to } = &c.op {
                if col == r && wrote(k) {
                    name = to.clone();
                }
            }
        }
        Some(name)
    };
    // The name a handle had just before change `upto`.
    let before = |r: &ColRef, upto: usize| -> Option<String> {
        let mut name = made_name(p, r)?;
        for (k, c) in p.changes.iter().enumerate().take(upto) {
            if let Op::RenameColumn { col, to } = &c.op {
                if col == r && wrote(k) {
                    name = to.clone();
                }
            }
        }
        Some(name)
    };
    let after_of = |n: &str| after(&ColRef::Name(n.to_string())).unwrap_or_else(|| n.into());
    let made_col = |r: &ColRef| matches!(r, ColRef::Made(_));

    let mut out = Undo::default();
    let mut changes: Vec<Change> = Vec::new();
    // Columns Apply removed come back first, so every other inverse may
    // name them, as `Made(k)` of this undo.
    let mut remade: HashMap<String, usize> = HashMap::new();
    let removed: Vec<usize> = (0..p.changes.len())
        .filter(|&i| wrote(i) && matches!(p.changes[i].op, Op::RemoveColumn { .. }))
        .collect();
    for &i in &removed {
        if let Some(Value::String(name)) = pre_of(i).and_then(|v| v.get("column")?.get("name")) {
            remade.insert(name.clone(), usize::MAX);
        }
    }
    let to_ref = |name: &str, remade: &HashMap<String, usize>| match remade.get(name) {
        Some(&k) if k != usize::MAX => Some(ColRef::Made(k)),
        Some(_) => None,
        None => {
            let n = after_of(name);
            w.board.column(&n).is_some().then_some(ColRef::Name(n))
        }
    };
    for &i in &removed {
        let Some(v) = pre_of(i) else { continue };
        let Some(col) = v
            .get("column")
            .cloned()
            .and_then(|c| serde_json::from_value::<crate::board::Column>(c).ok())
        else {
            continue;
        };
        let name = col.name.clone();
        let neighbour = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let (mut prev, mut next) = (neighbour("after"), neighbour("before"));
        if prev.is_none() && next.is_none() && v.get("after").is_none() {
            // A pre-image saved before neighbours were: by its place alone.
            let sorted = w.board.sorted_columns();
            match v.get("order").and_then(Value::as_u64).map(|o| o as usize) {
                Some(0) => next = sorted.first().map(|c| c.name.clone()),
                Some(o) => prev = sorted.get(o - 1).or(sorted.last()).map(|c| c.name.clone()),
                None => {}
            }
        }
        let k = changes.len();
        let prev = prev.and_then(|n| to_ref(&n, &remade));
        let next = next.and_then(|n| to_ref(&n, &remade));
        changes.push(Change {
            op: Op::NewColumn { name: name.clone(), after: prev.clone() },
            base: Base::None,
            why: String::new(),
        });
        remade.insert(name.clone(), k);
        // `add_column` with no `after` appends: a column that stood first
        // goes back before its old successor.
        if prev.is_none() {
            if let Some(next) = next {
                changes.push(Change {
                    op: Op::PlaceColumn { col: ColRef::Made(k), before: Some(next) },
                    base: Base::None,
                    why: String::new(),
                });
            }
        }
        // Its settings, after its place (a stack follows the column before
        // it), the environment before the rule that reads it.
        let mut keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
        if let (Some(on), Some(env)) = (
            keys.iter().position(|k| *k == "arrives_on"),
            keys.iter().position(|k| *k == "arrives_env"),
        ) {
            keys.swap(on, env);
        }
        for key in keys {
            let value = setting(&col.settings, key);
            if value.is_null() {
                continue;
            }
            let op = if MOVES.contains(&key) {
                match value.as_str().and_then(|n| to_ref(n, &remade)) {
                    Some(r) => Op::Target { col: ColRef::Made(k), key: key.into(), to: Some(r) },
                    None => {
                        out.lost.push(format!("{name}'s {key} rule"));
                        continue;
                    }
                }
            } else {
                Op::Setting { col: ColRef::Made(k), key: key.into(), value }
            };
            changes.push(Change { op, base: Base::None, why: String::new() });
        }
        out.lost.push(format!("other columns' rules that sent tickets to {name}"));
    }

    let mut overridden: Vec<String> = Vec::new();
    // Helpers Apply removed, each with the place it had. They go back last,
    // in the order of those places: each is then counted among the ones that
    // stood before it.
    let mut helpers: Vec<(usize, Change)> = Vec::new();
    for i in (0..p.changes.len()).rev().filter(|&i| wrote(i)) {
        let c = &p.changes[i];
        let base_value = c.base.value().cloned();
        let op_base = match &c.op {
            Op::CrownDoc { scope, text } => {
                let Some(v) = pre_of(i) else {
                    out.lost.push(format!("{} (no copy was kept)", scope.rail_label()));
                    continue;
                };
                let rev = (!text.trim().is_empty()).then(|| written_rev(text));
                if v.get("rev").and_then(Value::as_str) == Some("absent") {
                    Some((
                        Op::CrownDoc { scope: *scope, text: String::new() },
                        Base::Doc { rev, bytes: text.len() as u64 },
                    ))
                } else {
                    let mut original =
                        v.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
                    // Older records dropped one trailing newline. Recover it only
                    // when the recorded size and full-file revision agree.
                    if v.get("bytes").and_then(Value::as_u64) == Some(original.len() as u64 + 1) {
                        original.push('\n');
                    }
                    let hash =
                        crate::crowndoc::disk_rev(original.as_bytes(), original.len() as u64);
                    if v.get("rev").and_then(Value::as_str).and_then(parse_rev) != Some(hash) {
                        out.lost
                            .push(format!("{} (original bytes unavailable)", scope.rail_label()));
                        continue;
                    }
                    Some((Op::CrownDoc { scope: *scope, text: original }, Base::RestoreDoc { rev }))
                }
            }
            Op::NewTier { scope, tier } => Some((
                Op::RemoveTier { scope: *scope, id: tier.id.clone(), name: tier.name.clone() },
                Base::Tier { tier: tier.clone() },
            )),
            Op::TierField { scope: TierScope::Board, id, name, .. }
                if pre_of(i).is_some_and(Value::is_null) =>
            {
                // Apply made the board's own version of a machine tier:
                // undone, the board's copy goes and the machine's shows again.
                if overridden.contains(id) {
                    continue;
                }
                overridden.push(id.clone());
                // The copy exactly as Apply wrote it, so an edit made since to
                // any of its fields holds the removal: the machine's tier as
                // it stood when the first board field was laid (machine
                // fields this proposal wrote after that put back), with every
                // board field written. No machine tier, no copy to match.
                let first = (0..p.changes.len()).find(|&k| {
                    wrote(k)
                        && matches!(&p.changes[k].op,
                            Op::TierField { scope: TierScope::Board, id: j, .. } if j == id)
                });
                let base = w.machine.tiers.iter().find(|t| t.id == *id).cloned().and_then(|t| {
                    let mut expected = t;
                    for (k, f) in p.changes.iter().enumerate().filter(|(k, _)| wrote(*k)) {
                        match (&f.op, &f.base) {
                            (
                                Op::TierField { scope: TierScope::Machine, id: j, field, .. },
                                Base::Value { value: Value::String(was) },
                            ) if j == id && first.is_some_and(|first| k > first) => {
                                field.set(&mut expected, was).ok()?
                            }
                            _ => {}
                        }
                    }
                    for (k, f) in p.changes.iter().enumerate().filter(|(k, _)| wrote(*k)) {
                        if let Op::TierField {
                            scope: TierScope::Board, id: j, field, value, ..
                        } = &f.op
                        {
                            if j == id && Some(k) >= first {
                                field.set(&mut expected, value).ok()?;
                            }
                        }
                    }
                    Some(Base::Tier { tier: expected })
                });
                let base = base.unwrap_or(Base::None);
                Some((
                    Op::RemoveTier { scope: TierScope::Board, id: id.clone(), name: name.clone() },
                    base,
                ))
            }
            Op::TierField { scope, id, name, field, value } => match base_value {
                Some(Value::String(was)) => Some((
                    Op::TierField {
                        scope: *scope,
                        id: id.clone(),
                        name: if *field == TierField::Name { value.clone() } else { name.clone() },
                        field: *field,
                        value: was,
                    },
                    Base::Value { value: Value::String(value.clone()) },
                )),
                _ => None,
            },
            Op::RemoveTier { scope, name, .. } => {
                match pre_of(i).cloned().and_then(|v| serde_json::from_value::<Tier>(v).ok()) {
                    Some(tier) => {
                        out.lost.push(format!("tickets that had picked {name} keep the default"));
                        Some((Op::NewTier { scope: *scope, tier }, Base::None))
                    }
                    None => {
                        out.lost.push(format!("tier {name} (no copy was kept)"));
                        continue;
                    }
                }
            }
            Op::DefaultTier { scope, id, .. } => {
                let was = match base_value {
                    Some(Value::String(s)) => Some(s),
                    _ => None,
                };
                let name = |id: &Option<String>| {
                    id.as_ref().map_or_else(String::new, |id| {
                        Book::new(w.machine, w.board).get(id).map_or_else(|| id.clone(), |t| t.name)
                    })
                };
                let wrote_id = match scope {
                    TierScope::Machine => id.clone().filter(|i| i != tier::CLAUDE),
                    TierScope::Board => id.clone(),
                };
                Some((
                    Op::DefaultTier { scope: *scope, name: name(&was), id: was },
                    Base::Value { value: wrote_id.map_or(Value::Null, Value::String) },
                ))
            }
            Op::NewHelper { helper, .. } => Some((
                Op::RemoveHelper { id: helper.id.clone(), name: helper.name.clone() },
                Base::Helper { helper: helper.clone() },
            )),
            Op::HelperField { id, name, field, value } => match base_value {
                Some(Value::String(was)) => Some((
                    Op::HelperField {
                        id: id.clone(),
                        name: if *field == HelperField::Name {
                            value.clone()
                        } else {
                            name.clone()
                        },
                        field: *field,
                        value: was,
                    },
                    Base::Value { value: Value::String(value.clone()) },
                )),
                _ => None,
            },
            Op::RemoveHelper { name, .. } => match &c.base {
                Base::Helper { helper } => {
                    let at = pre_of(i).and_then(|v| v.get("at")?.as_u64()).map(|k| k as usize);
                    let op = Op::NewHelper { helper: helper.clone(), at };
                    let back = Change { op, base: Base::None, why: String::new() };
                    helpers.push((at.unwrap_or(usize::MAX), back));
                    continue;
                }
                _ => {
                    out.lost.push(format!("helper {name} (no copy was kept)"));
                    continue;
                }
            },
            Op::NewTag { name, group } => {
                Some((Op::UndoTag { name: name.clone(), group: *group, hand }, Base::None))
            }
            Op::UndoTag { .. } => None,
            // The column goes only as Apply left it: one the person edited
            // since holds the undo (T-1836). A pre-image saved before T-1836
            // has no `made` and is removed as it was then.
            Op::NewColumn { .. } => after(&ColRef::Made(i)).map(|n| {
                let base = match pre_of(i).and_then(|v| v.get("made")) {
                    Some(made) => Base::Value { value: made.clone() },
                    None => Base::None,
                };
                (Op::RemoveColumn { col: ColRef::Name(n) }, base)
            }),
            // What Apply did to a column it made goes with that column.
            Op::RenameColumn { col, .. }
            | Op::PlaceColumn { col, .. }
            | Op::Setting { col, .. }
            | Op::Target { col, .. }
                if made_col(col) =>
            {
                continue
            }
            Op::RenameColumn { col, to } => before(col, i).map(|from| {
                (Op::RenameColumn { col: ColRef::Name(to.clone()), to: from }, Base::None)
            }),
            Op::PlaceColumn { col, before: ahead } => {
                let Some(was) = base_value else { continue };
                let back = match &was {
                    Value::String(n) => match to_ref(n, &remade) {
                        Some(r) => Some(r),
                        None => {
                            out.lost.push(format!("{}'s place before {n}", shown(p, col)));
                            continue;
                        }
                    },
                    _ => None,
                };
                let now = ahead.as_ref().and_then(&after).map_or(Value::Null, Value::String);
                after(col).map(|n| {
                    (
                        Op::PlaceColumn { col: ColRef::Name(n), before: back },
                        Base::Value { value: now },
                    )
                })
            }
            Op::Setting { col, key, value } => after(col).map(|n| {
                (
                    Op::Setting {
                        col: ColRef::Name(n),
                        key: key.clone(),
                        value: base_value.unwrap_or(Value::Null),
                    },
                    Base::Value { value: value.clone() },
                )
            }),
            Op::Target { col, key, to } => {
                let back = match base_value {
                    Some(Value::String(n)) => match to_ref(&n, &remade) {
                        Some(r) => Some(r),
                        None => {
                            out.lost.push(format!("{} {key} → {n}", shown(p, col)));
                            continue;
                        }
                    },
                    _ => None,
                };
                let now = to.as_ref().and_then(&after).map_or(Value::Null, Value::String);
                after(col).map(|n| {
                    (
                        Op::Target { col: ColRef::Name(n), key: key.clone(), to: back },
                        Base::Value { value: now },
                    )
                })
            }
            Op::RemoveColumn { .. } => continue,
        };
        if let Some((op, base)) = op_base {
            changes.push(Change { op, base, why: String::new() });
        }
    }
    helpers.sort_by_key(|(at, _)| *at);
    changes.extend(helpers.into_iter().map(|(_, c)| c));
    out.proposal = Proposal {
        reason: format!("Undo: {}", p.reason),
        why: String::new(),
        changes,
        ..Proposal::default()
    };
    out
}

/// What the crown is told once the person undid an applied proposal.
pub fn undone_words(u: &Undo, plan: &Plan, w: &World<'_>) -> String {
    let p = &u.proposal;
    let (mut undone, mut left) = (Vec::new(), Vec::new());
    for i in 0..p.changes.len() {
        match plan.verdicts.get(i) {
            Some(Verdict::Apply | Verdict::AlreadySo) => undone.push(line(p, i)),
            Some(Verdict::Held(why) | Verdict::Refused(why)) => {
                left.push(format!("{} ({why})", line(p, i)))
            }
            _ => match step_status(p, i, w, &plan.board) {
                Status::Held(why) => left.push(format!("{} ({why})", line(p, i))),
                _ => left.push(line(p, i)),
            },
        }
    }
    let mut out = vec![format!("Undone {} of {}.", undone.len(), p.changes.len())];
    for (word, list) in
        [("undone", undone), ("left as it is", left), ("not restored", u.lost.clone())]
    {
        if !list.is_empty() {
            out.push(format!("{word}: {}", list.join("; ")));
        }
    }
    out.join("\n")
}
