mod access;
mod groups;
mod inbox;
mod members;
mod publish;
mod share;
mod site;

use appf_core::output::{print_json, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use serde_json::Value;

pub use access::{
    access_approve, access_list, access_request, is_access_request, page_of, request_id_of,
    request_rows, status_word,
};
pub use groups::{
    check_custom_space, find_group, group_add, group_create, group_delete, group_members,
    group_remove, group_rename, group_rows, groups_list, share_groups_add, share_groups_remove,
    shared_group_rows, space_group_add, space_group_remove, space_groups_list, uid_of, SpaceRole,
};
pub use inbox::{check_ids, inbox_act, inbox_list, notification_row, what, Action, Tab};
pub use members::{
    member_invite, member_link, member_remove, member_role, members_list, members_rows, Role,
};
pub use publish::{
    page_publish, page_published, page_unpublish, publish_lines, published_pages, PublishOptions,
};
pub use share::{
    access_label, general_access, share_add, share_link, share_list, share_remove, space_of, Access,
};
pub use site::{
    check_namespace, site_address, site_homepage, site_lines, site_namespace, site_show,
};

#[derive(Debug, Subcommand)]
pub enum Cmd {
    #[command(
        subcommand,
        about = "The members of the workspace, as Settings > People shows them: list, invite, change a role, remove"
    )]
    Members(MembersCmd),
    #[command(
        subcommand,
        about = "The groups of the workspace, as Settings > People > Groups shows them: list, create, rename, delete, add and remove members"
    )]
    Groups(GroupsCmd),
    #[command(
        subcommand,
        about = "Access requests: ask for access to a page you cannot open, list the requests sent to you, approve one"
    )]
    Access(AccessCmd),
    #[command(
        about = "The notifications of the bell: list the Inbox, Unread or Archived tab, mark them as read, archive them"
    )]
    Inbox(InboxArgs),
    #[command(
        about = "The site of the workspace, as Sites in the web app shows it: the namespace of the published pages and the homepage"
    )]
    Site(SiteArgs),
}

#[derive(Debug, Subcommand)]
pub enum GroupsCmd {
    #[command(about = "List the groups with their number of members and spaces")]
    List,
    #[command(about = "Create a group, as Create group does, and print its id")]
    Create {
        #[arg(allow_hyphen_values = true, help = "Name of the new group")]
        name: String,
    },
    #[command(about = "Rename a group")]
    Rename {
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        name: String,
    },
    #[command(
        about = "Delete a group. Its members lose the access the group gave them to pages and spaces"
    )]
    Delete {
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(long, help = "Confirm that the group is deleted")]
        yes: bool,
    },
    #[command(about = "List the people in a group")]
    Members {
        #[arg(help = "Name or id of the group")]
        group: String,
    },
    #[command(about = "Add members of the workspace to a group. Guests cannot be in a group")]
    Add {
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(required = true, help = "Email addresses of members of the workspace")]
        emails: Vec<String>,
    },
    #[command(about = "Take people out of a group")]
    Rm {
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(required = true, help = "Email addresses")]
        emails: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AccessCmd {
    #[command(
        about = "Ask the owner of the workspace for access to a page you cannot open, as Request access does. The owner gets an email with an Approve link"
    )]
    Request {
        #[arg(
            value_name = "LINK|VIEW_ID",
            help = "The link of the page (…/app/WORKSPACE_ID/VIEW_ID), or its view id in the workspace of -w"
        )]
        page: String,
    },
    #[command(
        about = "List the access requests sent to you: who asked for which page. They are notifications of the bell"
    )]
    List,
    #[command(
        about = "Approve an access request, as the Approve button of its email does: the person can then view the page"
    )]
    Approve {
        #[arg(
            value_name = "LINK|REQUEST_ID",
            help = "The Approve link of the email (…/app/approve-request?request_id=ID), or the request id"
        )]
        request: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SpaceGroupCmd {
    #[command(about = "List the groups that have access to a space, with their role")]
    List {
        #[arg(help = "Name or view id of the space")]
        space: String,
    },
    #[command(
        about = "Give a group access to a space with custom access, or change its role, as Manage Space does"
    )]
    Add {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(
            long,
            value_enum,
            default_value = "member",
            help = "The role of the group in the space"
        )]
        role: SpaceRole,
        #[arg(
            long,
            help = "Confirm that the group becomes Space owner and can manage the space"
        )]
        yes: bool,
    },
    #[command(about = "Take away the access a group has to a space with custom access")]
    Rm {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(help = "Name or id of the group")]
        group: String,
        #[arg(long, help = "Confirm that the members of the group lose access")]
        yes: bool,
    },
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SiteArgs {
    #[command(subcommand)]
    pub action: Option<SiteCmd>,
}

#[derive(Debug, Subcommand)]
pub enum SiteCmd {
    #[command(
        about = "Change the namespace: the part of the address of every published page after the server's address"
    )]
    Namespace {
        #[arg(help = "The new namespace, such as my-team")]
        namespace: String,
    },
    #[command(
        about = "Set the homepage: the published page that the address of the namespace opens"
    )]
    Homepage {
        #[arg(
            required_unless_present = "remove",
            conflicts_with = "remove",
            help = "Space/Page path or view id of a published page"
        )]
        path: Option<String>,
        #[arg(long, help = "Take the homepage away")]
        remove: bool,
    },
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct InboxArgs {
    #[command(subcommand)]
    pub action: Option<InboxCmd>,
    #[arg(
        long,
        conflicts_with = "archived",
        help = "Only the notifications not read yet (the Unread tab)"
    )]
    pub unread: bool,
    #[arg(long, help = "The archived notifications (the Archived tab)")]
    pub archived: bool,
    #[arg(long, default_value_t = 50, help = "Most notifications to show")]
    pub limit: usize,
}

#[derive(Debug, Subcommand)]
pub enum InboxCmd {
    #[command(about = "Mark notifications as read")]
    Read(Targets),
    #[command(about = "Archive notifications: they leave the Inbox for the Archived tab")]
    Archive(Targets),
}

#[derive(Debug, Args)]
pub struct Targets {
    #[arg(
        required_unless_present = "all",
        conflicts_with = "all",
        help = "Notification ids (the ID column of `appf inbox`)"
    )]
    pub ids: Vec<String>,
    #[arg(long, help = "Every notification of the Inbox")]
    pub all: bool,
}

#[derive(Debug, Subcommand)]
pub enum MembersCmd {
    #[command(
        about = "List the members of the workspace with their role, and the pending invitations"
    )]
    List,
    #[command(
        about = "Invite people to the workspace as members. The server emails each one an invitation; once they accept, they see the workspace"
    )]
    Invite {
        #[arg(required = true, help = "Email addresses")]
        emails: Vec<String>,
    },
    #[command(
        about = "Change the role of a member: turn a guest into a member, or a member into a guest. A member sees every page of the public spaces"
    )]
    Role {
        #[arg(help = "Email address of the member")]
        email: String,
        #[arg(value_enum, help = "The new role")]
        role: Role,
    },
    #[command(about = "Remove people from the workspace. They lose access to all its pages")]
    Rm {
        #[arg(required = true, help = "Email addresses")]
        emails: Vec<String>,
        #[arg(long, help = "Confirm that they lose access")]
        yes: bool,
    },
    #[command(
        about = "Print the invite link of the workspace (Copy link). Anyone who has the link can join the workspace"
    )]
    Link {
        #[arg(
            long,
            help = "Make a new link (Generate new link); the old one stops working"
        )]
        new: bool,
    },
}

#[derive(Debug, Args)]
pub struct PublishArgs {
    #[arg(help = "Space/Page path or view id")]
    pub path: String,
    #[arg(
        long,
        value_name = "NAME",
        allow_hyphen_values = true,
        help = "The last part of the public address. The server picks one when left out"
    )]
    pub name: Option<String>,
    #[arg(
        long,
        value_enum,
        value_name = "on|off",
        help = "Let visitors comment on the published page"
    )]
    pub comments: Option<Switch>,
    #[arg(
        long,
        value_enum,
        value_name = "on|off",
        help = "Let visitors copy the published page into their own workspace (Duplicate as template)"
    )]
    pub duplicate: Option<Switch>,
}

impl PublishArgs {
    pub fn options(&self) -> PublishOptions {
        PublishOptions {
            name: self.name.clone(),
            comments: self.comments.map(Switch::is_on),
            duplicate: self.duplicate.map(Switch::is_on),
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    pub fn is_on(self) -> bool {
        matches!(self, Switch::On)
    }
}

#[derive(Debug, Subcommand)]
pub enum ShareCmd {
    #[command(
        about = "List who has access to a page and their access level, and the general access of the page"
    )]
    List {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(
        about = "Share a page with people or groups, or change their access. They can then open it; the server emails each person, and a person outside the workspace joins it as a guest",
        override_usage = "appf page share add <PATH> [EMAIL]... [--group <GROUP>]... [--access <ACCESS>]",
        group(ArgGroup::new("who").required(true).multiple(true).args(["emails", "groups"]))
    )]
    Add {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(help = "Email addresses")]
        emails: Vec<String>,
        #[arg(
            long = "group",
            value_name = "GROUP",
            help = "Name or id of a group; repeat it for several"
        )]
        groups: Vec<String>,
        #[arg(
            long,
            value_enum,
            default_value = "view",
            help = "What they can do with the page"
        )]
        access: Access,
    },
    #[command(
        about = "Take away the access of people or groups to a page",
        override_usage = "appf page share rm <PATH> [EMAIL]... [--group <GROUP>]... --yes",
        group(ArgGroup::new("who").required(true).multiple(true).args(["emails", "groups"]))
    )]
    Rm {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(help = "Email addresses")]
        emails: Vec<String>,
        #[arg(
            long = "group",
            value_name = "GROUP",
            help = "Name or id of a group; repeat it for several"
        )]
        groups: Vec<String>,
        #[arg(long, help = "Confirm that they lose access")]
        yes: bool,
    },
    #[command(
        about = "Print the link to a page in the web app (Copy link). Only people with access can open it"
    )]
    Link {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Members(cmd) => match cmd {
            MembersCmd::List => members_list(ctx).await,
            MembersCmd::Invite { emails } => member_invite(ctx, &emails).await,
            MembersCmd::Role { email, role } => member_role(ctx, &email, role).await,
            MembersCmd::Rm { emails, yes } => member_remove(ctx, &emails, yes).await,
            MembersCmd::Link { new } => member_link(ctx, new).await,
        },
        Cmd::Groups(cmd) => match cmd {
            GroupsCmd::List => groups_list(ctx).await,
            GroupsCmd::Create { name } => group_create(ctx, &name).await,
            GroupsCmd::Rename { group, name } => group_rename(ctx, &group, &name).await,
            GroupsCmd::Delete { group, yes } => group_delete(ctx, &group, yes).await,
            GroupsCmd::Members { group } => group_members(ctx, &group).await,
            GroupsCmd::Add { group, emails } => group_add(ctx, &group, &emails).await,
            GroupsCmd::Rm { group, emails } => group_remove(ctx, &group, &emails).await,
        },
        Cmd::Access(cmd) => match cmd {
            AccessCmd::Request { page } => access_request(ctx, &page).await,
            AccessCmd::List => access_list(ctx).await,
            AccessCmd::Approve { request } => access_approve(ctx, &request).await,
        },
        Cmd::Inbox(args) => match args.action {
            Some(InboxCmd::Read(t)) => inbox_act(ctx, Action::Read, &t.ids, t.all).await,
            Some(InboxCmd::Archive(t)) => inbox_act(ctx, Action::Archive, &t.ids, t.all).await,
            None => {
                let tab = if args.archived {
                    Tab::Archived
                } else if args.unread {
                    Tab::Unread
                } else {
                    Tab::Inbox
                };
                inbox_list(ctx, tab, args.limit).await
            }
        },
        Cmd::Site(args) => match args.action {
            None => site_show(ctx).await,
            Some(SiteCmd::Namespace { namespace }) => site_namespace(ctx, &namespace).await,
            Some(SiteCmd::Homepage { path, .. }) => site_homepage(ctx, path.as_deref()).await,
        },
    }
}

pub async fn run_share(ctx: &Ctx, cmd: ShareCmd) -> Result<()> {
    match cmd {
        ShareCmd::List { path } => share_list(ctx, &path).await,
        ShareCmd::Add {
            path,
            emails,
            groups,
            access,
        } => {
            if !emails.is_empty() {
                share_add(ctx, &path, &emails, access).await?;
            }
            if !groups.is_empty() {
                share_groups_add(ctx, &path, &groups, access).await?;
            }
            Ok(())
        }
        ShareCmd::Rm {
            path,
            emails,
            groups,
            yes,
        } => {
            if !emails.is_empty() {
                share_remove(ctx, &path, &emails, yes).await?;
            }
            if !groups.is_empty() {
                share_groups_remove(ctx, &path, &groups, yes).await?;
            }
            Ok(())
        }
        ShareCmd::Link { path } => share_link(ctx, &path).await,
    }
}

fn print_done(ctx: &Ctx, value: &Value, lines: &[String]) {
    if ctx.json {
        print_json(value);
        return;
    }
    for line in lines {
        println!("{}", term_safe_line(line));
    }
}

fn check_emails(emails: &[String]) -> Result<Vec<String>> {
    emails
        .iter()
        .map(|email| {
            let email = email.trim();
            let (name, domain) = email.split_once('@').unwrap_or_default();
            if name.is_empty() || domain.is_empty() || email.contains(char::is_whitespace) {
                return Err(Error::Validation(format!(
                    "{email:?} is not an email address"
                )));
            }
            Ok(email.to_string())
        })
        .collect()
}

fn needs_yes(yes: bool, what: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "{what} Run it again with --yes to confirm."
    )))
}
