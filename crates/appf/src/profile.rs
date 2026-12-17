use std::path::{Path, PathBuf};

use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use appf_folder::{check_emoji, check_web_address, upload_image};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};

const ASSET_BANNER: &str = "image://asset-image?path=assets/images/profile_banner/banner_";
const COLOR_BANNER: &str = "image://color-image?color=";

#[derive(Debug, Subcommand)]
pub enum ProfileCmd {
    #[command(
        about = "Change the profile of Settings > Profile in this workspace. What is left out stays as it is"
    )]
    Set(ProfileSetArgs),
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
pub struct ProfileSetArgs {
    #[arg(
        long,
        group = "change",
        allow_hyphen_values = true,
        help = "Display name: the name the other members of this workspace see"
    )]
    name: Option<String>,
    #[arg(
        long,
        group = "change",
        allow_hyphen_values = true,
        help = "About me: a short text, Markdown and links allowed. An empty text removes it"
    )]
    about: Option<String>,
    #[arg(
        long,
        group = "change",
        value_name = "EMOJI",
        conflicts_with_all = ["avatar_file", "remove_avatar"],
        help = "Avatar: one emoji, as Edit Avatar > Emoji does"
    )]
    avatar: Option<String>,
    #[arg(
        long,
        group = "change",
        value_name = "IMAGE",
        conflicts_with = "remove_avatar",
        help = "Avatar: upload this image file, as Edit Avatar > Upload does"
    )]
    avatar_file: Option<PathBuf>,
    #[arg(
        long,
        group = "change",
        help = "Remove the avatar, as Edit Avatar > Remove does: the first letter of the name shows again"
    )]
    remove_avatar: bool,
    #[arg(
        long,
        group = "change",
        value_enum,
        conflicts_with_all = ["banner_url", "banner_file"],
        help = "Banner Image: one of the web app's eight Wallpapers"
    )]
    banner: Option<Banner>,
    #[arg(
        long,
        group = "change",
        value_name = "URL",
        conflicts_with = "banner_file",
        help = "Banner Image: the image at this web address, as a Custom Image"
    )]
    banner_url: Option<String>,
    #[arg(
        long,
        group = "change",
        value_name = "IMAGE",
        help = "Banner Image: upload this image file, as Custom Image > Upload does"
    )]
    banner_file: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Uploaded {
    avatar: Option<String>,
    banner: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Banner {
    #[value(help = "Purple picture, the default")]
    Purple,
    #[value(help = "Blue picture")]
    Blue,
    #[value(help = "Yellow picture")]
    Yellow,
    #[value(help = "Pink picture")]
    Pink,
    #[value(help = "Plain light purple")]
    LightPurple,
    #[value(help = "Plain light green")]
    LightGreen,
    #[value(help = "Plain light yellow")]
    LightYellow,
    #[value(help = "Plain light pink")]
    LightPink,
}

impl Banner {
    const ALL: [Banner; 8] = [
        Banner::Purple,
        Banner::Blue,
        Banner::Yellow,
        Banner::Pink,
        Banner::LightPurple,
        Banner::LightGreen,
        Banner::LightYellow,
        Banner::LightPink,
    ];

    fn stored(self) -> String {
        match self {
            Banner::Purple => format!("{ASSET_BANNER}purple.png"),
            Banner::Blue => format!("{ASSET_BANNER}blue.png"),
            Banner::Yellow => format!("{ASSET_BANNER}yellow.png"),
            Banner::Pink => format!("{ASSET_BANNER}pink.png"),
            Banner::LightPurple => format!("{COLOR_BANNER}0xffe6e6fa"),
            Banner::LightGreen => format!("{COLOR_BANNER}0xffe9f5d7"),
            Banner::LightYellow => format!("{COLOR_BANNER}0xfffcf5cf"),
            Banner::LightPink => format!("{COLOR_BANNER}0xfffae3e3"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Banner::Purple => "purple",
            Banner::Blue => "blue",
            Banner::Yellow => "yellow",
            Banner::Pink => "pink",
            Banner::LightPurple => "light-purple",
            Banner::LightGreen => "light-green",
            Banner::LightYellow => "light-yellow",
            Banner::LightPink => "light-pink",
        }
    }
}

pub fn banner_text(stored: Option<&str>) -> String {
    match stored.filter(|stored| !stored.is_empty()) {
        None => Banner::Purple.name().to_string(),
        Some(stored) => Banner::ALL
            .into_iter()
            .find(|banner| banner.stored().eq_ignore_ascii_case(stored))
            .map_or_else(|| stored.to_string(), |banner| banner.name().to_string()),
    }
}

pub fn profile_update(
    args: &ProfileSetArgs,
    current: &Value,
    uploaded: &Uploaded,
) -> Result<Value> {
    let kept = |key: &str| current.get(key).cloned().unwrap_or(Value::Null);
    let name = match &args.name {
        Some(name) if name.trim().is_empty() => {
            return Err(Error::Validation(
                "The display name cannot be empty.".into(),
            ))
        }
        Some(name) => json!(name.trim()),
        None => kept("name"),
    };
    let description = match &args.about {
        Some(about) if about.trim().is_empty() => Value::Null,
        Some(about) => json!(about.trim()),
        None => kept("description"),
    };
    let avatar = match (&args.avatar, &uploaded.avatar) {
        (Some(emoji), _) => {
            check_emoji(emoji).map_err(|_| {
                Error::Validation(format!(
                    "'{}' is not an emoji. Give one emoji, such as 🦊, or an image with --avatar-file.",
                    term_safe_line(emoji)
                ))
            })?;
            json!(emoji)
        }
        (_, Some(url)) => json!(url),
        _ if args.remove_avatar => Value::Null,
        _ => kept("avatar_url"),
    };
    let (cover, custom) = match (&args.banner, &args.banner_url, &uploaded.banner) {
        (Some(banner), _, _) => (json!(banner.stored()), kept("custom_image_url")),
        (_, Some(url), _) => {
            check_web_address(url)?;
            (json!(url), json!(url))
        }
        (_, _, Some(url)) => (json!(url), json!(url)),
        _ => (kept("cover_image_url"), kept("custom_image_url")),
    };
    Ok(json!({
        "name": name,
        "avatar_url": avatar,
        "cover_image_url": cover,
        "custom_image_url": custom,
        "description": description,
    }))
}

pub fn profile_lines(profile: &Value) -> Vec<String> {
    let text = |key: &str| term_safe_line(str_field(profile, key, ""));
    let or_dash = |text: String| if text.is_empty() { "-".into() } else { text };
    vec![
        format!("display name: {}", text("name")),
        format!("email:        {}", text("email")),
        format!("about me:     {}", or_dash(text("description"))),
        format!(
            "banner:       {}",
            term_safe_line(&banner_text(
                profile.get("cover_image_url").and_then(Value::as_str)
            ))
        ),
        format!("avatar:       {}", or_dash(text("avatar_url"))),
    ]
}

fn profile_path(ws: &str, end: &str) -> String {
    format!("/api/workspace/{ws}/{end}")
}

pub async fn profile_show(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let profile = ctx
        .get(&profile_path(&ws, "workspace-profile"), &[])
        .await?;
    if ctx.json {
        print_json(&profile);
    } else {
        for line in profile_lines(&profile) {
            println!("{line}");
        }
    }
    Ok(())
}

async fn upload(ctx: &Ctx, ws: &str, file: Option<&Path>) -> Result<Option<String>> {
    match file {
        Some(file) => Ok(Some(upload_image(ctx, ws, ws, file).await?)),
        None => Ok(None),
    }
}

pub async fn profile_set(ctx: &Ctx, args: &ProfileSetArgs) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let current = ctx
        .get(&profile_path(&ws, "workspace-profile"), &[])
        .await?;
    let checked = profile_update(args, &current, &Uploaded::default())?;
    let uploaded = Uploaded {
        avatar: upload(ctx, &ws, args.avatar_file.as_deref()).await?,
        banner: upload(ctx, &ws, args.banner_file.as_deref()).await?,
    };
    let body = if args.avatar_file.is_some() || args.banner_file.is_some() {
        profile_update(args, &current, &uploaded)?
    } else {
        checked
    };
    ctx.send(
        Method::PUT,
        &profile_path(&ws, "update-member-profile"),
        Some(body),
    )
    .await?;
    profile_show(ctx).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_args(line: &[&str]) -> ProfileSetArgs {
        #[derive(clap::Parser)]
        struct Line {
            #[command(subcommand)]
            cmd: ProfileCmd,
        }
        let mut args = vec!["profile", "set"];
        args.extend_from_slice(line);
        match <Line as clap::Parser>::parse_from(args).cmd {
            ProfileCmd::Set(args) => args,
        }
    }

    fn profile_update_now(args: &ProfileSetArgs, current: &Value) -> Result<Value> {
        profile_update(args, current, &Uploaded::default())
    }

    fn current() -> Value {
        json!({
            "uid": "1",
            "name": "Ada",
            "email": "user@example.com",
            "avatar_url": "🦊",
            "cover_image_url": "image://color-image?color=0xffe9f5d7",
            "custom_image_url": null,
            "description": "I test things",
        })
    }

    #[test]
    fn every_field_is_sent_and_the_ones_left_out_keep_their_value() {
        let body = profile_update_now(&set_args(&["--name", " Grace "]), &current()).unwrap();
        assert_eq!(
            body,
            json!({
                "name": "Grace",
                "avatar_url": "🦊",
                "cover_image_url": "image://color-image?color=0xffe9f5d7",
                "custom_image_url": null,
                "description": "I test things",
            })
        );
    }

    #[test]
    fn wallpapers_are_stored_as_the_web_app_stores_them() {
        let body = profile_update_now(&set_args(&["--banner", "blue"]), &current()).unwrap();
        assert_eq!(
            body["cover_image_url"],
            "image://asset-image?path=assets/images/profile_banner/banner_blue.png"
        );
        let body = profile_update_now(&set_args(&["--banner", "light-pink"]), &current()).unwrap();
        assert_eq!(
            body["cover_image_url"],
            "image://color-image?color=0xfffae3e3"
        );
        assert_eq!(body["name"], "Ada");
    }

    #[test]
    fn a_banner_from_the_web_is_the_custom_image_too() {
        let url = "https://example.com/wide.png";
        let body = profile_update_now(&set_args(&["--banner-url", url]), &current()).unwrap();
        assert_eq!(body["cover_image_url"], url);
        assert_eq!(body["custom_image_url"], url);
        assert!(profile_update_now(&set_args(&["--banner-url", "wide.png"]), &current()).is_err());
    }

    #[test]
    fn an_emoji_avatar_is_stored_as_the_emoji_and_the_rest_stays() {
        let body = profile_update_now(&set_args(&["--avatar", "🐙"]), &current()).unwrap();
        assert_eq!(body["avatar_url"], "🐙");
        assert_eq!(body["name"], "Ada");
        assert_eq!(body["cover_image_url"], current()["cover_image_url"]);
        for wrong in ["", "ab", "🐙 🦊"] {
            let refused = profile_update_now(&set_args(&["--avatar", wrong]), &current());
            assert!(refused.unwrap_err().to_string().contains("--avatar-file"));
        }
    }

    #[test]
    fn uploaded_images_become_the_avatar_and_the_custom_banner() {
        let url = "https://example.com/api/file_storage/w/v1/blob/w/f";
        let uploaded = Uploaded {
            avatar: Some(format!("{url}1")),
            banner: Some(format!("{url}2")),
        };
        let args = set_args(&["--avatar-file", "me.png", "--banner-file", "wide.png"]);
        let body = profile_update(&args, &current(), &uploaded).unwrap();
        assert_eq!(body["avatar_url"], format!("{url}1"));
        assert_eq!(body["cover_image_url"], format!("{url}2"));
        assert_eq!(body["custom_image_url"], format!("{url}2"));
        assert_eq!(body["description"], "I test things");
    }

    #[test]
    fn the_avatar_is_removed_as_edit_avatar_remove_does_and_the_rest_stays() {
        let body = profile_update_now(&set_args(&["--remove-avatar"]), &current()).unwrap();
        assert_eq!(body["avatar_url"], Value::Null);
        assert_eq!(body["cover_image_url"], current()["cover_image_url"]);
        assert_eq!(body["description"], "I test things");
    }

    #[test]
    fn an_empty_about_removes_it_and_an_empty_name_is_refused() {
        let body = profile_update_now(&set_args(&["--about", ""]), &current()).unwrap();
        assert_eq!(body["description"], Value::Null);
        assert!(profile_update_now(&set_args(&["--name", "  "]), &current()).is_err());
    }

    #[test]
    fn the_banner_is_named_as_a_wallpaper_or_shown_as_its_address() {
        assert_eq!(banner_text(None), "purple");
        assert_eq!(
            banner_text(Some("image://color-image?color=0xFFE9F5D7")),
            "light-green"
        );
        assert_eq!(
            banner_text(Some("https://example.com/wide.png")),
            "https://example.com/wide.png"
        );
    }

    #[test]
    fn the_profile_reads_as_the_settings_show_it() {
        let lines = profile_lines(&current());
        assert_eq!(lines[0], "display name: Ada");
        assert_eq!(lines[2], "about me:     I test things");
        assert_eq!(lines[3], "banner:       light-green");
        let empty = profile_lines(&json!({"name": "Ada"}));
        assert_eq!(empty[2], "about me:     -");
    }
}
