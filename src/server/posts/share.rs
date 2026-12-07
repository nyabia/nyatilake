use crate::models::{
    account::Account,
    note::{Note, Visibility},
    site::ShareMetadata,
};

fn short(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .take(max)
        .collect()
}

fn profile_image(user: &Account) -> String {
    if user.host.is_none()
        && !user.username.is_empty()
        && user
            .username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        format!("/avatar/@{}", user.username)
    } else {
        format!("{}/icon-192.png", crate::ui::PWA)
    }
}

fn metadata(title: String, description: &str, image: String) -> ShareMetadata {
    let origin = crate::server::config().public_url.trim_end_matches('/');
    ShareMetadata {
        title: short(&title, 140),
        description: short(description, 160),
        image: format!("{origin}{image}"),
    }
}

pub(super) fn note(note: &Note, viewer: Option<&str>) -> Option<ShareMetadata> {
    if viewer.is_some() || note.visibility != Visibility::Public {
        return None;
    }
    let subject = if note.pure_renote {
        note.renote_target.as_deref()?
    } else {
        note
    };
    if subject.visibility != Visibility::Public {
        return None;
    }
    let warning = note.cw.as_deref().or(subject.cw.as_deref());
    let image = if warning.is_none() && subject.author.host.is_none() {
        subject
            .attachments
            .iter()
            .filter(|a| {
                !a.sensitive
                    && !a.unavailable
                    && matches!(
                        a.mime_type.as_str(),
                        "image/jpeg" | "image/png" | "image/webp"
                    )
            })
            .find_map(|a| {
                let path = a.preview_url.as_deref()?;
                (!a.id.is_empty()
                    && a.id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    && path == format!("/media/{}/preview", a.id))
                .then(|| path.to_owned())
            })
    } else {
        None
    };
    Some(metadata(
        format!("{}님의 글 · NyatiLake", subject.author.display_name),
        warning.unwrap_or(&subject.text),
        image.unwrap_or_else(|| profile_image(&subject.author)),
    ))
}

pub(in crate::server) fn profile(user: &Account, viewer: Option<&str>) -> Option<ShareMetadata> {
    viewer.is_none().then(|| {
        metadata(
            format!("{} (@{}) · NyatiLake", user.display_name, user.handle()),
            &user.bio,
            profile_image(user),
        )
    })
}
