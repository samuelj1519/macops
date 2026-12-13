//! Resolve native IDs before aliases. A user registration remains read-only even when absent.
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::cli::ObjectArgs;
use crate::i18n::{t, tf1};
use crate::mise::{
    self,
    agents::{self, Action},
};
use crate::native_app::Inventory;
use crate::object::ObjectKey;

type Failure = (u8, String);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Domain {
    Agent { explicit_id: bool },
    App,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    Show,
    Write(Action),
}
impl Intent {
    fn accepts_version(self, domain: Domain) -> bool {
        matches!(self, Self::Write(Action::Uninstall))
            || self == Self::Show && domain == Domain::App
    }
}

pub(crate) enum Choice {
    Target(ObjectArgs),
    Builtin(&'static BuiltinAgent),
    Native(ObjectArgs, Inventory),
    Registered {
        user: UserAgent,
        version: Option<String>,
    },
    Cancel,
}
fn choose(keys: &[Candidate]) -> Result<Option<usize>, Failure> {
    use crate::terminal::{picker, presentation};
    if !presentation::tty() {
        let items = keys
            .iter()
            .map(Candidate::hint)
            .collect::<Vec<_>>()
            .join("\n");
        return Err((3, tf1("app.err.ambiguous", "items", &items)));
    }
    let rows: Vec<_> = keys.iter().map(Candidate::cells).collect();
    let hdr = ["app.col.manager", "app.col.id", "app.col.scope"].map(t);
    picker::choose_row(&hdr, &rows, t("app.title.multi_objects")).map_err(|e| (1, e.to_string()))
}
fn matches_user(u: &UserAgent, base: &str, precise: bool) -> bool {
    u.mise_id.as_deref() == Some(base)
        || !precise
            && (u.name.eq_ignore_ascii_case(base) || u.executable.eq_ignore_ascii_case(base))
}
fn pick_agent(hits: &[UserAgent], spec: Option<&BuiltinAgent>) -> Result<Option<usize>, Failure> {
    use crate::terminal::{picker, presentation};
    let mut rows: Vec<_> = hits
        .iter()
        .map(|u| {
            vec![
                u.name.clone(),
                u.mise_id.as_ref().unwrap_or(&u.executable).clone(),
            ]
        })
        .collect();
    if let Some(b) = spec {
        rows.push(vec![b.name.clone(), b.id.clone()]);
    }
    if !presentation::tty() {
        let items = rows
            .iter()
            .map(|r| format!("{} · {}", r[0], agent_hint(&r[1])))
            .collect::<Vec<_>>()
            .join("\n");
        return Err((
            3,
            tf1("mise_agents.err.ambiguous_target", "matches", &items),
        ));
    }
    let hdr = ["agent.col.agent", "app.col.id"].map(t);
    picker::choose_row(&hdr, &rows, t("app.title.multi_objects")).map_err(|e| (1, e.to_string()))
}
fn agent_hint(id: &str) -> String {
    format!("mo agent show --id {}", crate::util::shell_arg(id))
}

fn registered(
    user: UserAgent,
    domain: Domain,
    intent: Intent,
    suffix: &str,
) -> Result<Choice, Failure> {
    match intent {
        Intent::Show => Ok(Choice::Registered {
            user,
            version: suffix.strip_prefix('@').map(str::to_owned),
        }),
        Intent::Write(_) => Err((
            if domain == Domain::App { 4 } else { 1 },
            t("mise_agents.err.not_managed").into(),
        )),
    }
}

enum Candidate {
    Native(ObjectKey),
    Launcher(&'static BuiltinAgent),
    Registered(UserAgent, Option<ObjectKey>),
}

impl Candidate {
    fn registered(user: UserAgent, suffix: &str) -> Self {
        let key = user
            .mise_id
            .as_ref()
            .map(|id| ObjectKey::new("mise", &format!("{id}{suffix}"), "global"));
        Self::Registered(user, key)
    }

    fn hint(&self) -> String {
        match self {
            Self::Native(key) | Self::Registered(_, Some(key)) => key.flags(),
            Self::Launcher(spec) => agent_hint(&spec.id),
            Self::Registered(user, None) => agent_hint(&user.executable),
        }
    }
    fn cells(&self) -> Vec<String> {
        match self {
            Self::Native(key) | Self::Registered(_, Some(key)) => {
                vec![key.manager.clone(), key.id.clone(), key.scope.clone()]
            }
            Self::Launcher(spec) => vec!["PATH".into(), spec.executable.clone(), "global".into()],
            Self::Registered(user, None) => {
                vec!["PATH".into(), user.executable.clone(), "global".into()]
            }
        }
    }
}

fn filter_visible_users(
    hits: Vec<UserAgent>,
    precise: bool,
    domain: Domain,
    intent: Intent,
) -> Result<Vec<UserAgent>, Failure> {
    if precise || hits.is_empty() {
        return Ok(hits);
    }
    let (mut visible, mut need_mise) = (Vec::new(), Vec::new());
    for user in hits {
        if agents::launcher(&user.executable).is_some() {
            visible.push(user);
        } else if user.mise_id.is_some() {
            need_mise.push(user);
        }
    }
    if need_mise.is_empty() {
        return Ok(visible);
    }
    match mise::open(None) {
        Ok(session) => {
            let (inv, errors) = agents::agent_inventory(Some(&session), &[], &need_mise);
            if !errors.is_empty() && matches!(intent, Intent::Write(_)) {
                return Err((4, errors.join(" / ")));
            }
            for user in need_mise {
                let present = user
                    .mise_id
                    .as_deref()
                    .and_then(|id| inv.get(id))
                    .is_some_and(|rows| !rows.is_empty());
                if present || !errors.is_empty() {
                    visible.push(user);
                }
            }
            Ok(visible)
        }
        Err(mise::MiseError::NotFound)
            if domain != Domain::App && matches!(intent, Intent::Write(_)) =>
        {
            Ok(visible)
        }
        Err(err) if matches!(intent, Intent::Write(_)) => Err((4, mise::reason(&err))),
        Err(_) => {
            visible.extend(need_mise);
            Ok(visible)
        }
    }
}

fn app_choice(
    token: &str,
    scope: Option<&str>,
    precise: bool,
    users: Vec<UserAgent>,
    builtin: Option<&'static BuiltinAgent>,
    suffix: &str,
    intent: Intent,
) -> Result<Option<Choice>, Failure> {
    let mut inventory = Inventory::scan(None);
    let native_rows = inventory.rows(Some(token), scope);
    let mut candidates: Vec<_> = native_rows
        .iter()
        .map(|(s, i)| Candidate::Native(s.records[*i].key.clone()))
        .collect();
    let incomplete = matches!(intent, Intent::Write(_)) && inventory.notices.iter().any(|n| n.2);
    let only_builtin = candidates.is_empty() && users.is_empty();
    let choose_version = intent == Intent::Write(Action::Uninstall) && suffix.is_empty();
    if precise
        || !candidates
            .iter()
            .any(|c| matches!(c, Candidate::Native(k) if k.id == token))
    {
        candidates.extend(
            users
                .into_iter()
                .map(|user| Candidate::registered(user, suffix)),
        );
        if let Some(spec) = builtin.filter(|_| !only_builtin || choose_version) {
            let rows = agents::installed(spec).map_err(|e| (4, mise::reason(&e)))?;
            let mut add =
                |id: &str| candidates.push(Candidate::Native(ObjectKey::new("mise", id, "global")));
            let mut matching = rows
                .iter()
                .filter(|row| suffix.is_empty() || suffix.strip_prefix('@') == Some(&row.version));
            if intent == Intent::Write(Action::Uninstall) {
                for row in matching {
                    add(&format!("{}@{}", spec.id, row.version));
                }
            } else if matching.next().is_some() {
                add(&format!("{}{suffix}", spec.id));
            } else if intent == Intent::Show
                && suffix.is_empty()
                && let Some(launcher) = agents::launcher(&spec.executable)
                && !native_rows
                    .iter()
                    .any(|(snap, idx)| snap.owns_launcher(*idx, &launcher))
            {
                candidates.push(Candidate::Launcher(spec));
            }
        }
    }
    let selected = if candidates.len() > 1 {
        let Some(index) = choose(&candidates)? else {
            return Ok(Some(Choice::Cancel));
        };
        candidates.swap_remove(index)
    } else if incomplete {
        return Err((4, t("app.err.query_incomplete").into()));
    } else if only_builtin {
        // Even a single version requires an explicit uninstall target.
        return Ok(None);
    } else if let Some(candidate) = candidates.pop() {
        candidate
    } else {
        return Ok(None);
    };
    let key = match selected {
        Candidate::Registered(user, _) => {
            return registered(user, Domain::App, intent, suffix).map(Some);
        }
        Candidate::Launcher(spec) => return Ok(Some(Choice::Builtin(spec))),
        Candidate::Native(key)
            if key.manager == "mise" && intent == Intent::Show && suffix.is_empty() =>
        {
            // Open the same agent detail as an unambiguous name, including every version.
            return Ok(None);
        }
        Candidate::Native(key) => key,
    };
    let args = ObjectArgs::of(&key.manager, &key.id, &key.scope);
    Ok(Some(if key.manager == "mise" {
        Choice::Target(args)
    } else {
        inventory.notices.retain(|n| n.0.name() == key.manager);
        Choice::Native(args, inventory)
    }))
}

fn choose_uninstall_version(managed: &'static BuiltinAgent) -> Result<Option<Choice>, Failure> {
    let rows = agents::installed(managed).map_err(|e| (4, mise::reason(&e)))?;
    if rows.len() <= 1 {
        return Ok(None);
    }
    let mut cands: Vec<_> = rows
        .iter()
        .map(|r| {
            Candidate::Native(ObjectKey::new(
                "mise",
                &format!("{}@{}", managed.id, r.version),
                "global",
            ))
        })
        .collect();
    let Some(idx) = choose(&cands)? else {
        return Ok(Some(Choice::Cancel));
    };
    if let Candidate::Native(key) = cands.swap_remove(idx) {
        return Ok(Some(Choice::Target(ObjectArgs::of(
            &key.manager,
            &key.id,
            &key.scope,
        ))));
    }
    Ok(None)
}

pub(crate) fn recognize(
    mut raw: ObjectArgs,
    domain: Domain,
    intent: Intent,
) -> Result<Choice, Failure> {
    let Some(tok) = raw.id.as_deref() else {
        return Ok(Choice::Target(raw));
    };
    if raw.manager.as_deref().is_some_and(|m| m != "mise")
        || raw.scope.as_deref().is_some_and(|s| s != "global")
    {
        return Ok(Choice::Target(raw));
    }
    let builtin = catalog::builtin().map_err(|e| (4, e.to_owned()))?;
    let users = catalog::user(builtin).0;
    // A full native ID may itself contain '@'. Never split a known ID.
    let exact = |k: &str| {
        builtin.agents.iter().any(|b| b.id == k)
            || users.iter().any(|u| u.mise_id.as_deref() == Some(k))
    };
    let (base, suffix) = tok
        .rsplit_once('@')
        .filter(|(_, v)| intent.accepts_version(domain) && !v.is_empty() && !exact(tok))
        .map_or((tok, ""), |(b, _)| (b, &tok[b.len()..]));
    let precise = exact(base);
    let matches = |u: &UserAgent| {
        let needs_mise = raw.manager.is_some() || (intent == Intent::Show && !suffix.is_empty());
        matches_user(u, base, precise) && (!needs_mise || u.mise_id.is_some())
    };
    let mut hits: Vec<_> = users.into_iter().filter(matches).collect();
    hits = filter_visible_users(hits, precise, domain, intent)?;
    if matches!(domain, Domain::Agent { explicit_id: true })
        && !precise
        && let Some(i) = hits
            .iter()
            .position(|u| u.mise_id.is_none() && u.executable == base)
    {
        return registered(hits.swap_remove(i), domain, intent, suffix);
    }
    let spec = builtin
        .agents
        .iter()
        .find(|b| b.id == base || !precise && agents::hit_builtin(b, base));
    if spec.is_none() && hits.is_empty() {
        return Ok(Choice::Target(raw));
    }
    let managed_id = spec.filter(|s| s.mise_directory.is_some());
    if domain == Domain::App && raw.manager.is_none() && managed_id.is_none_or(|s| s.id != base) {
        if let Some(choice) = app_choice(
            tok,
            raw.scope.as_deref(),
            precise,
            hits,
            spec,
            suffix,
            intent,
        )? {
            return Ok(choice);
        }
    } else if !hits.is_empty() {
        let index = if hits.len() == 1 && spec.is_none() {
            0
        } else {
            let Some(i) = pick_agent(&hits, spec)? else {
                return Ok(Choice::Cancel);
            };
            i
        };
        if index < hits.len() {
            return registered(hits.swap_remove(index), domain, intent, suffix);
        }
    }
    if let Some(sp) = spec {
        if intent == Intent::Show && suffix.is_empty() {
            if raw.manager.is_some() && managed_id.is_none() {
                return Err((1, t("app.err.no_match").into()));
            }
            return Ok(Choice::Builtin(sp));
        }
        if intent == Intent::Write(Action::Uninstall)
            && suffix.is_empty()
            && let Some(managed) = managed_id
            && let Some(choice) = choose_uninstall_version(managed)?
        {
            return Ok(choice);
        }
        raw.id = Some(format!("{}{suffix}", sp.id));
        if managed_id.is_some() {
            raw.manager = Some("mise".into());
            raw.scope.get_or_insert_with(|| "global".into());
        }
    }
    Ok(Choice::Target(raw))
}
