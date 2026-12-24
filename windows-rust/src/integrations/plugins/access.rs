//! Inheritance uses opaque IDs and profile-local overlays. It cannot write
//! through to the owner or copy their data, URL, form or network permission.
use super::*;

pub(super) fn owner(d: &Data) -> Option<&Profile> {
    let p = d.active();
    (p.inherited_plugins && p.slot != 1)
        .then(|| d.profiles.iter().find(|p| p.slot == 1 && !p.needs_pin()))
        .flatten()
}

fn signature(primary: &Profile, repo: &Repository) -> String {
    digest(
        json!([
            primary.identity.owner,
            primary.identity.server,
            primary.identity.remote_id,
            primary.account.as_ref().map(|a| (&a.base, &a.user)),
            repo.id,
            repo.consent,
            repo.enabled,
            repo.network,
            repo.scrapers
                .iter()
                .map(|s| (&s.id, &s.digest, s.enabled, s.network))
                .collect::<Vec<_>>()
        ])
        .to_string(),
    )
}
fn grant<'a>(p: &'a Profile, id: &str, sig: &str) -> Option<&'a Grant> {
    p.plugins.shared.get(id).filter(|g| g.signature == sig)
}

pub fn effective(d: &Data) -> Plugins {
    let p = d.active();
    let mut plugins = Plugins {
        enabled: !p.needs_pin() && p.plugins.enabled,
        group_by_repository: p.plugins.group_by_repository,
        ..Default::default()
    };
    if p.needs_pin() {
        return plugins;
    }
    if !p.inherited_plugins || p.slot == 1 {
        return p.plugins.clone();
    }
    let Some(primary) = owner(d) else {
        return plugins;
    };
    for r in &primary.plugins.repositories {
        let sig = signature(primary, r);
        let local = grant(p, &r.id, &sig);
        let mut shared = Repository {
            id: r.id.clone(),
            name: r.name.clone(),
            version: r.version.clone(),
            enabled: primary.plugins.enabled
                && r.enabled
                && local.map_or(!p.plugins.shared.contains_key(&r.id), |g| g.enabled),
            network: local.is_some_and(|g| g.network),
            ..Default::default()
        };
        for s in &r.scrapers {
            if !s.installed() || !s.enabled {
                continue;
            }
            let g = grant(p, &s.id, &sig);
            shared.scrapers.push(Scraper {
                id: s.id.clone(),
                name: s.name.clone(),
                version: s.version.clone(),
                types: s.types.clone(),
                languages: s.languages.clone(),
                formats: s.formats.clone(),
                compatible: true,
                manifest_enabled: true,
                has_settings: s.has_settings,
                enabled: g.map_or(!p.plugins.shared.contains_key(&s.id), |g| g.enabled),
                network: g.is_some_and(|g| g.network),
                code: s.code.clone(),
                digest: s.digest.clone(),
                schema: g.map_or_else(Vec::new, |g| g.schema.clone()),
                settings: g.map_or_else(|| json!({}), |g| g.settings.clone()),
                ..Default::default()
            });
        }
        if !shared.scrapers.is_empty() {
            plugins.repositories.push(shared)
        }
    }
    plugins
}

fn edit(p: &mut Profile, change: impl FnOnce(&mut Plugins) -> Result<()>) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let mut next = p.plugins.clone();
    change(&mut next)?;
    next.validate_size()?;
    // Reopening a form returns its schema again. Preserve the revision and
    // in-flight invocations when validation produced no effective change.
    if next != p.plugins {
        next.bump();
        p.plugins = next;
    }
    Ok(())
}

fn shared_grant(plugins: &mut Plugins, id: &str, signature: &str) -> Grant {
    plugins
        .shared
        .remove(id)
        .filter(|g| g.signature == signature)
        .unwrap_or_else(|| Grant {
            signature: signature.to_owned(),
            settings: json!({}),
            enabled: true,
            ..Default::default()
        })
}

pub fn configure_shared(
    d: &mut Data,
    repository: &str,
    scraper: Option<&str>,
    enabled: bool,
    network: bool,
) -> Result<()> {
    if !d.active().inherited_plugins || d.active_slot == 1 {
        return configure(d.active_mut(), repository, scraper, enabled, network);
    }
    let primary = owner(d).ok_or(STALE)?;
    let repo = primary.plugins.repository(repository).ok_or(STALE)?;
    if enabled
        && (!primary.plugins.enabled
            || !repo.enabled
            || !repo.scrapers.iter().any(|s| s.enabled && s.installed()))
    {
        return Err(DISABLED.into());
    }
    if let Some(id) = scraper
        && !repo
            .scrapers
            .iter()
            .any(|s| s.id == id && s.enabled && s.installed())
    {
        return Err(DISABLED.into());
    }
    let sig = signature(primary, repo);
    let id = scraper.unwrap_or(repository);
    let children = repo
        .scrapers
        .iter()
        .map(|s| s.id.clone())
        .collect::<Vec<_>>();
    edit(d.active_mut(), |plugins| {
        let mut g = shared_grant(plugins, id, &sig);
        g.enabled = enabled;
        g.network = network && enabled;
        if scraper.is_none() && !g.network {
            for id in children {
                if let Some(child) = plugins.shared.get_mut(&id) {
                    child.network = false
                }
            }
        }
        plugins.shared.insert(id.into(), g);
        Ok(())
    })
}

fn update_local(
    p: &mut Profile,
    id: &str,
    schema: Option<Vec<Field>>,
    values: Option<&Value>,
) -> Result<()> {
    check_local(p)?;
    edit(p, |plugins| {
        let s = plugins
            .repositories
            .iter_mut()
            .filter(|r| r.enabled)
            .flat_map(|r| r.scrapers.iter_mut())
            .find(|s| s.id == id)
            .ok_or(STALE)?;
        if !plugins.enabled || !s.has_settings || !s.installed() || !s.enabled {
            return Err(DISABLED.into());
        }
        if let Some(fields) = schema {
            if fields != s.schema {
                s.settings = json!({})
            }
            s.schema = fields;
        }
        if let Some(values) = values {
            s.settings = form::validate(&s.schema, values)?;
            s.pending = None;
        }
        Ok(())
    })
}
fn update_data(
    d: &mut Data,
    id: &str,
    schema: Option<Vec<Field>>,
    values: Option<&Value>,
) -> Result<()> {
    if !d.active().inherited_plugins || d.active_slot == 1 {
        return update_local(d.active_mut(), id, schema, values);
    }
    let view = effective(d);
    let s = view
        .repositories
        .iter()
        .filter(|r| r.enabled)
        .flat_map(|r| &r.scrapers)
        .find(|s| s.id == id)
        .ok_or(STALE)?;
    if !view.enabled || !s.enabled || !s.has_settings || !s.installed() {
        return Err(DISABLED.into());
    }
    let primary = owner(d).ok_or(STALE)?;
    let repo = primary
        .plugins
        .repositories
        .iter()
        .find(|r| r.scrapers.iter().any(|s| s.id == id))
        .ok_or(STALE)?;
    let sig = signature(primary, repo);
    edit(d.active_mut(), |plugins| {
        let mut g = shared_grant(plugins, id, &sig);
        if let Some(fields) = schema {
            if fields != g.schema {
                g.settings = json!({})
            }
            g.schema = fields;
        }
        if let Some(values) = values {
            g.settings = form::validate(&g.schema, values)?;
        }
        plugins.shared.insert(id.to_owned(), g);
        Ok(())
    })
}

pub(super) fn set_layout(p: &mut Profile, id: &str, layout: Vec<Field>) -> Result<()> {
    update_local(p, id, Some(layout), None)
}
pub(super) fn set_layout_data(d: &mut Data, id: &str, layout: Vec<Field>) -> Result<()> {
    update_data(d, id, Some(layout), None)
}
pub fn set_values(p: &mut Profile, id: &str, values: &Value) -> Result<()> {
    update_local(p, id, None, Some(values))
}
pub fn set_shared_values(d: &mut Data, id: &str, values: &Value) -> Result<()> {
    update_data(d, id, None, Some(values))
}

/// Explicit restore only, after the user approved identical code and its
/// field definitions. The previous desktop used unscoped settings keys.
pub fn restore_values(p: &mut Profile, id: &str) -> Result<()> {
    check_local(p)?;
    let s = p.plugins.scraper(id).ok_or(STALE)?;
    let saved = s
        .pending
        .as_ref()
        .filter(|(digest, _)| digest == &s.digest)
        .ok_or(STALE)?
        .1
        .clone();
    set_values(p, id, &saved)
}
