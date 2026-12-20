use appf_core::collab_edit::{
    delete_database_field, fetch_collab_doc, rename_database_field, COLLAB_TYPE_DATABASE_ROW,
    FIELD_TYPE_RELATION,
};
use appf_core::collab_fields::{
    add_database_field, change_type_option, database_fields, row_json, CellChange, DatabaseField,
    NewCell, TypeOptionChange,
};
use appf_core::output::{print_json, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::Args;
use futures::stream::{self, StreamExt, TryStreamExt};
use serde_json::{json, Value};
use yrs::Doc;

use crate::columns::open_with_fields_in_view_order;
use crate::kinds::field_type_name;
use crate::links::linked_rows;
use crate::open::OpenDatabase;
use crate::values::{number_in, text_in};

const ROWS_AT_ONCE: usize = 8;

#[derive(Debug, Args, Default, Clone)]
pub struct TwoWayArgs {
    #[arg(
        long,
        help = "Relation field: make the relation two-way, as the \"Two-way relation\" switch of the web app does. \
                The related database gets a relation field that links back, and a link set on one side shows on \
                the other"
    )]
    pub two_way: bool,
    #[arg(
        long,
        value_name = "NAME",
        requires = "two_way",
        allow_hyphen_values = true,
        help = "With --two-way: the name of the field in the related database. Without it, the field gets the \
                name of this field"
    )]
    pub reciprocal_name: Option<String>,
}

pub fn two_way_option(database_id: &str, other_side: Option<&str>) -> Value {
    let mut option = json!({"database_id": database_id, "is_two_way": true,
                            "source_limit": 0, "target_limit": 0});
    if let Some(other_side) = other_side {
        option["reciprocal_field_id"] = json!(other_side);
    }
    option
}

pub fn is_two_way(field: &DatabaseField) -> bool {
    field.option.get("is_two_way") == Some(&json!(true))
}

pub fn other_side_of(field: &DatabaseField) -> Option<&str> {
    let id = text_in(&field.option, "reciprocal_field_id");
    (is_two_way(field) && !id.is_empty()).then_some(id)
}

pub fn add_reciprocal_field(
    doc: &Doc,
    related_id: &str,
    source_id: &str,
    source_field_id: &str,
    name: &str,
    source_limit: i64,
) -> Result<String> {
    let mut option = two_way_option(source_id, Some(source_field_id));
    option["target_limit"] = json!(source_limit);
    add_database_field(doc, related_id, name, FIELD_TYPE_RELATION, &option)
}

fn set_target_limit(doc: &Doc, database_id: &str, field_id: &str, limit: i64) -> Result<()> {
    change_type_option(
        doc,
        database_id,
        field_id,
        &TypeOptionChange {
            field_type: FIELD_TYPE_RELATION,
            set: &json!({"target_limit": limit}),
            remove: &[],
            becomes_the_type: false,
        },
    )
}

pub struct LimitOnTheOtherSide<'a> {
    related: Option<OpenDatabase<'a>>,
    field_id: String,
}

impl<'a> LimitOnTheOtherSide<'a> {
    pub async fn find(
        open: &OpenDatabase<'a>,
        field: &DatabaseField,
    ) -> Result<Option<LimitOnTheOtherSide<'a>>> {
        let related_id = text_in(&field.option, "database_id");
        if related_id.is_empty() || other_side_of(field).is_none() {
            return Ok(None);
        }
        let related = open_related(open, related_id).await?;
        let found = field_with_id(related.as_ref().unwrap_or(open), other_side_of(field))
            .filter(|found| why_not_the_link_back(found, &open.id, &field.id).is_none())
            .map(|found| found.id.clone());
        Ok(found.map(|field_id| LimitOnTheOtherSide { related, field_id }))
    }

    pub async fn set(&self, open: &OpenDatabase<'_>, limit: i64) -> Result<()> {
        match &self.related {
            None => set_target_limit(&open.doc, &open.id, &self.field_id, limit),
            Some(related) => {
                set_target_limit(&related.doc, &related.id, &self.field_id, limit)?;
                related.save().await.map(|_| ())
            }
        }
    }
}

pub fn point_to_reciprocal(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    reciprocal_id: &str,
    reciprocal_name: &str,
) -> Result<()> {
    change_type_option(
        doc,
        database_id,
        field_id,
        &TypeOptionChange {
            field_type: FIELD_TYPE_RELATION,
            set: &json!({
                "is_two_way": true,
                "reciprocal_field_id": reciprocal_id,
                "reciprocal_field_name": reciprocal_name,
            }),
            remove: &[],
            becomes_the_type: false,
        },
    )
}

pub fn forget_reciprocal(doc: &Doc, database_id: &str, field_id: &str) -> Result<()> {
    change_type_option(
        doc,
        database_id,
        field_id,
        &TypeOptionChange {
            field_type: FIELD_TYPE_RELATION,
            set: &json!({"is_two_way": false}),
            remove: &["reciprocal_field_id", "reciprocal_field_name"],
            becomes_the_type: false,
        },
    )
}

pub fn backfill_plan(
    links: &[(String, Vec<String>)],
    related_rows: &[String],
) -> Vec<(String, Vec<String>)> {
    let mut plan: Vec<(String, Vec<String>)> = Vec::new();
    for (source, targets) in links {
        for target in targets.iter().filter(|id| related_rows.contains(id)) {
            let at = match plan.iter().position(|(id, _)| id == target) {
                Some(at) => at,
                None => {
                    plan.push((target.clone(), Vec::new()));
                    plan.len() - 1
                }
            };
            if !plan[at].1.contains(source) {
                plan[at].1.push(source.clone());
            }
        }
    }
    plan
}

fn reciprocal_name<'n>(given: Option<&'n str>, field_name: &'n str) -> Result<&'n str> {
    match given.map(str::trim) {
        Some("") => Err(Error::Validation(
            "--reciprocal-name must not be empty. Nothing was changed.".into(),
        )),
        Some(name) => Ok(name),
        None => Ok(field_name.trim()),
    }
}

fn refuse_a_taken_name(
    fields: &[DatabaseField],
    database_id: &str,
    name: &str,
    own_id: Option<&str>,
) -> Result<()> {
    let wanted = name.to_lowercase();
    match fields
        .iter()
        .filter(|field| Some(field.id.as_str()) != own_id)
        .find(|field| field.name.trim().to_lowercase() == wanted)
    {
        Some(holder) => Err(Error::Validation(format!(
            "Database {database_id} already has a field named {name:?} (field id {}). Give the field on the \
             other side of the relation another name with --reciprocal-name. Nothing was changed.",
            term_safe_line(&holder.id)
        ))),
        None => Ok(()),
    }
}

fn relation_field<'f>(open: &'f OpenDatabase<'_>, token: &str) -> Result<&'f DatabaseField> {
    let field = open.field(token)?;
    if field.field_type != FIELD_TYPE_RELATION {
        return Err(Error::Validation(format!(
            "Field {:?} is a {} field; --two-way and --one-way are for a relation field. Nothing was changed.",
            field.name,
            field_type_name(field.field_type)
        )));
    }
    Ok(field)
}

pub struct Reciprocal {
    pub database_id: String,
    pub field_id: String,
    pub name: String,
    pub rows_linked: usize,
}

impl Reciprocal {
    pub fn json(&self) -> Value {
        json!({
            "database_id": self.database_id,
            "field_id": self.field_id,
            "name": self.name,
            "rows_linked": self.rows_linked,
        })
    }
}

pub struct Source<'s> {
    pub field_id: &'s str,
    pub field_name: &'s str,
    pub reciprocal_name: Option<&'s str>,
    pub has_cells: bool,
    pub limit: i64,
}

pub async fn open_related<'a>(
    open: &OpenDatabase<'a>,
    related_id: &str,
) -> Result<Option<OpenDatabase<'a>>> {
    if related_id == open.id {
        return Ok(None);
    }
    Ok(Some(
        OpenDatabase::open(open.ctx, open.ws, related_id).await?,
    ))
}

pub async fn make_two_way(
    open: &OpenDatabase<'_>,
    related: &OpenDatabase<'_>,
    source: &Source<'_>,
) -> Result<Reciprocal> {
    let name = reciprocal_name(source.reciprocal_name, source.field_name)?;
    refuse_a_taken_name(
        &database_fields(&related.doc, &related.id)?,
        &related.id,
        name,
        None,
    )?;
    let reciprocal_id = add_reciprocal_field(
        &related.doc,
        &related.id,
        &open.id,
        source.field_id,
        name,
        source.limit,
    )?;
    point_to_reciprocal(&open.doc, &open.id, source.field_id, &reciprocal_id, name)?;
    if related.id != open.id {
        related.save().await?;
    }
    let finish = async {
        let rows_linked = if source.has_cells {
            backfill(open, source.field_id, related, &reciprocal_id).await?
        } else {
            0
        };
        open.save().await?;
        Ok::<usize, Error>(rows_linked)
    };
    let rows_linked = finish.await.map_err(|e| {
        Error::Other(format!(
            "The field {name:?} ({reciprocal_id}) was made in database {}, but the relation is not two-way yet: {e}. \
             To start again, delete it with `appf db field rm {} {reciprocal_id} --yes`, then run this again.",
            related.id, related.id
        ))
    })?;
    Ok(Reciprocal {
        database_id: related.id.clone(),
        field_id: reciprocal_id,
        name: name.to_string(),
        rows_linked,
    })
}

async fn links_of(
    ctx: &Ctx,
    ws: &str,
    rows: Vec<String>,
    field_id: &str,
) -> Result<Vec<(String, Vec<String>)>> {
    stream::iter(rows)
        .map(|row_id| async move {
            let doc = fetch_collab_doc(&ctx.client, ws, &row_id, COLLAB_TYPE_DATABASE_ROW).await?;
            let linked = linked_rows(&row_json(&doc, &row_id)?, field_id);
            Ok::<_, Error>((row_id, linked))
        })
        .buffered(ROWS_AT_ONCE)
        .try_collect()
        .await
}

async fn backfill(
    open: &OpenDatabase<'_>,
    field_id: &str,
    related: &OpenDatabase<'_>,
    reciprocal_id: &str,
) -> Result<usize> {
    let links = links_of(open.ctx, open.ws, open.row_ids(), field_id).await?;
    let changes = backfill_plan(&links, &related.row_ids())
        .into_iter()
        .map(|(target, sources)| {
            let cell = CellChange {
                field_id: reciprocal_id.to_string(),
                field_type: FIELD_TYPE_RELATION,
                cell: NewCell::List(sources),
            };
            (target, vec![cell])
        })
        .collect();
    related.change_cells(changes).await
}

async fn rename_reciprocal(
    open: &OpenDatabase<'_>,
    related: &OpenDatabase<'_>,
    field: &DatabaseField,
    reciprocal: &DatabaseField,
    new_name: &str,
) -> Result<bool> {
    let stored = text_in(&field.option, "reciprocal_field_name");
    if reciprocal.name == new_name && stored == new_name {
        return Ok(false);
    }
    refuse_a_taken_name(&related.fields, &related.id, new_name, Some(&reciprocal.id))?;
    if reciprocal.name != new_name {
        rename_database_field(&related.doc, &related.id, &reciprocal.id, new_name)?;
        if related.id != open.id {
            related.save().await?;
        }
    }
    point_to_reciprocal(&open.doc, &open.id, &field.id, &reciprocal.id, new_name)?;
    open.save().await?;
    Ok(true)
}

fn field_with_id<'f>(related: &'f OpenDatabase<'_>, id: Option<&str>) -> Option<&'f DatabaseField> {
    let id = id?;
    related.fields.iter().find(|f| f.id == id && !f.primary)
}

pub async fn set_two_way(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    args: &TwoWayArgs,
) -> Result<()> {
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let field = relation_field(&open, token)?;
    let related_id = text_in(&field.option, "database_id");
    if related_id.is_empty() {
        return Err(Error::Validation(format!(
            "Relation field {:?} links to no database yet. Set one with `appf db field set --relation` first.",
            field.name
        )));
    }
    let other = open_related(&open, related_id).await?;
    let related = other.as_ref().unwrap_or(&open);
    if let Some(reciprocal) = field_with_id(related, other_side_of(field)) {
        let changed = match args.reciprocal_name.as_deref() {
            Some(given) => {
                let given = reciprocal_name(Some(given), &field.name)?;
                rename_reciprocal(&open, related, field, reciprocal, given).await?
            }
            None => false,
        };
        let name = match (changed, args.reciprocal_name.as_deref()) {
            (true, Some(given)) => given.trim(),
            _ => reciprocal.name.as_str(),
        };
        if ctx.json {
            print_json(&json!({
                "field_id": field.id, "name": field.name, "is_two_way": true, "changed": changed,
                "reciprocal": {"database_id": related.id, "field_id": reciprocal.id, "name": name},
            }));
        } else if changed {
            println!(
                "Relation field {} is two-way already; its field {} on the other side is named {} now",
                quoted(&field.name),
                term_safe_line(&reciprocal.id),
                quoted(name)
            );
        } else {
            println!(
                "Relation field {} is two-way already, with field {} ({}) on the other side. Nothing was changed.",
                quoted(&field.name),
                quoted(name),
                term_safe_line(&reciprocal.id)
            );
        }
        return Ok(());
    }
    let source = Source {
        field_id: &field.id,
        field_name: &field.name,
        reciprocal_name: args.reciprocal_name.as_deref(),
        has_cells: true,
        limit: number_in(&field.option, "source_limit").unwrap_or(0),
    };
    let reciprocal = make_two_way(&open, related, &source).await?;
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "name": field.name, "is_two_way": true, "changed": true,
            "reciprocal": reciprocal.json(),
        }));
    } else {
        println!(
            "Relation field {} is two-way now. Field {} ({}) of database {} links back; {} row(s) of it got links",
            quoted(&field.name),
            quoted(&reciprocal.name),
            term_safe_line(&reciprocal.field_id),
            term_safe_line(&reciprocal.database_id),
            reciprocal.rows_linked
        );
    }
    Ok(())
}

fn why_not_the_link_back(
    found: &DatabaseField,
    source_db: &str,
    source_field: &str,
) -> Option<String> {
    let named = format!(
        "Field {} ({})",
        quoted(&found.name),
        term_safe_line(&found.id)
    );
    if found.field_type != FIELD_TYPE_RELATION {
        return Some(format!(
            "{named} is a {} field, not a relation, so it does not link back",
            field_type_name(found.field_type)
        ));
    }
    let database = text_in(&found.option, "database_id");
    if database != source_db {
        return Some(format!(
            "{named} is a relation to database {}, not to this one, so it does not link back",
            term_safe_line(database)
        ));
    }
    let reciprocal = text_in(&found.option, "reciprocal_field_id");
    if !reciprocal.is_empty() && reciprocal != source_field {
        return Some(format!(
            "{named} links back to field {}, not to this one",
            term_safe_line(reciprocal)
        ));
    }
    None
}

pub async fn set_one_way(ctx: &Ctx, ws: &str, db_arg: &str, token: &str, yes: bool) -> Result<()> {
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let field = relation_field(&open, token)?;
    if !is_two_way(field) {
        if ctx.json {
            print_json(
                &json!({"field_id": field.id, "name": field.name, "is_two_way": false, "changed": false}),
            );
        } else {
            println!(
                "Relation field {} is one-way already. Nothing was changed.",
                quoted(&field.name)
            );
        }
        return Ok(());
    }
    let related_id = text_in(&field.option, "database_id");
    let other = match other_side_of(field) {
        Some(_) if !related_id.is_empty() => open_related(&open, related_id).await?,
        _ => None,
    };
    let related = other.as_ref().unwrap_or(&open);
    let found = field_with_id(related, other_side_of(field));
    let kept = found.and_then(|f| {
        why_not_the_link_back(f, &open.id, &field.id)
            .map(|reason| format!("{reason}; it was not deleted."))
    });
    let reciprocal = found.filter(|_| kept.is_none());
    let gone =
        reciprocal.map(|f| json!({"database_id": related.id, "field_id": f.id, "name": f.name}));
    if let (Some(reciprocal), false) = (reciprocal, yes) {
        if ctx.json {
            print_json(&json!({"would_delete": gone}));
        } else {
            println!(
                "Would make relation field {} one-way and delete field {} ({}) of database {} for good, \
                 with the links it holds.",
                quoted(&field.name),
                quoted(&reciprocal.name),
                term_safe_line(&reciprocal.id),
                term_safe_line(&related.id)
            );
        }
        return Err(Error::Validation(
            "Nothing was changed. Run it again with --yes to delete the field on the other side for good."
                .into(),
        ));
    }
    if let Some(reciprocal) = reciprocal {
        delete_database_field(&related.doc, &related.id, &reciprocal.id)?;
        if related.id != open.id {
            related.save().await?;
        }
    }
    forget_reciprocal(&open.doc, &open.id, &field.id)?;
    open.save().await?;
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "name": field.name, "is_two_way": false, "changed": true,
            "deleted": gone, "kept_because": kept,
        }));
    } else {
        if let Some(kept) = &kept {
            println!("{kept}");
        }
        match reciprocal {
            Some(reciprocal) => println!(
                "Relation field {} is one-way now; deleted field {} ({}) of database {}",
                quoted(&field.name),
                quoted(&reciprocal.name),
                term_safe_line(&reciprocal.id),
                term_safe_line(&related.id)
            ),
            None => println!("Relation field {} is one-way now", quoted(&field.name)),
        }
    }
    Ok(())
}

fn quoted(name: &str) -> String {
    term_safe_line(&format!("{name:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use appf_core::collab_fields::database_views;
    use yrs::{Map, MapPrelim, Transact};

    #[test]
    fn a_two_way_option_links_back_to_the_field_on_the_other_side() {
        assert_eq!(
            two_way_option("db-1", Some("f2")),
            json!({"database_id": "db-1", "is_two_way": true, "reciprocal_field_id": "f2",
                   "source_limit": 0, "target_limit": 0})
        );
        assert!(two_way_option("db-1", None)
            .get("reciprocal_field_id")
            .is_none());
    }

    fn database_with_views(id: &str, views: &[&str]) -> Doc {
        let doc = Doc::new();
        {
            let root = doc.get_or_insert_map("data");
            let mut txn = doc.transact_mut();
            let database = root.insert(&mut txn, "database", MapPrelim::default());
            database.insert(&mut txn, "id", id);
            let fields = database.insert(&mut txn, "fields", MapPrelim::default());
            let title = fields.insert(&mut txn, "t1", MapPrelim::default());
            title.insert(&mut txn, "id", "t1");
            title.insert(&mut txn, "name", "Name");
            title.insert(&mut txn, "ty", 0);
            title.insert(&mut txn, "is_primary", true);
            let all = database.insert(&mut txn, "views", MapPrelim::default());
            for view_id in views {
                let view = all.insert(&mut txn, *view_id, MapPrelim::default());
                view.insert(&mut txn, "id", *view_id);
                view.insert(&mut txn, "name", *view_id);
                view.insert(
                    &mut txn,
                    "field_orders",
                    yrs::ArrayPrelim::from([yrs::Any::from(std::collections::HashMap::from([(
                        "id".to_string(),
                        yrs::Any::from("t1"),
                    )]))]),
                );
                view.insert(&mut txn, "field_settings", MapPrelim::default());
                view.insert(&mut txn, "row_orders", yrs::ArrayPrelim::default());
            }
        }
        doc
    }

    #[test]
    fn the_field_on_the_other_side_links_back_and_shows_in_every_view() {
        let doc = database_with_views("db-b", &["v1", "v2"]);
        let id = add_reciprocal_field(&doc, "db-b", "db-a", "fa", "Orders", 1).expect("added");
        assert_eq!(id.len(), 6);
        let fields = database_fields(&doc, "db-b").expect("fields");
        let made = fields.iter().find(|f| f.id == id).expect("made");
        assert_eq!(made.name, "Orders");
        assert_eq!(made.field_type, FIELD_TYPE_RELATION);
        let mut wanted = two_way_option("db-a", Some("fa"));
        wanted["target_limit"] = json!(1);
        assert_eq!(made.option, wanted);
        let views = database_views(&doc, "db-b").expect("views");
        assert_eq!(views.len(), 2);
        for view in views {
            assert_eq!(view.field_ids, vec!["t1".to_string(), id.clone()]);
            assert_eq!(view.field_settings[&id]["visibility"], json!(0));
        }
    }

    #[test]
    fn a_relation_made_two_way_names_its_field_on_the_other_side() {
        let doc = database_with_views("db-a", &["v1"]);
        let field = add_database_field(
            &doc,
            "db-a",
            "Items",
            FIELD_TYPE_RELATION,
            &json!({"database_id": "db-b", "is_two_way": false, "source_limit": 0, "target_limit": 0}),
        )
        .expect("added");
        point_to_reciprocal(&doc, "db-a", &field, "rf0001", "Orders").expect("pointed");
        let option = |doc: &Doc| {
            database_fields(doc, "db-a")
                .expect("fields")
                .into_iter()
                .find(|f| f.id == field)
                .expect("field")
                .option
        };
        assert_eq!(
            option(&doc),
            json!({"database_id": "db-b", "is_two_way": true, "source_limit": 0, "target_limit": 0,
                   "reciprocal_field_id": "rf0001", "reciprocal_field_name": "Orders"})
        );
        forget_reciprocal(&doc, "db-a", &field).expect("forgot");
        assert_eq!(
            option(&doc),
            json!({"database_id": "db-b", "is_two_way": false, "source_limit": 0, "target_limit": 0})
        );
    }

    #[test]
    fn a_relation_to_its_own_database_gets_both_fields_in_one_database() {
        let doc = database_with_views("db-a", &["v1"]);
        let field = add_database_field(
            &doc,
            "db-a",
            "Parent",
            FIELD_TYPE_RELATION,
            &json!({"database_id": "db-a", "is_two_way": false}),
        )
        .expect("added");
        let other =
            add_reciprocal_field(&doc, "db-a", "db-a", &field, "Children", 0).expect("made");
        point_to_reciprocal(&doc, "db-a", &field, &other, "Children").expect("pointed");
        let fields = database_fields(&doc, "db-a").expect("fields");
        let by_id = |id: &str| fields.iter().find(|f| f.id == id).expect("field").clone();
        assert_eq!(other_side_of(&by_id(&field)), Some(other.as_str()));
        assert_eq!(other_side_of(&by_id(&other)), Some(field.as_str()));
    }

    #[test]
    fn the_backfill_links_each_related_row_back_to_the_rows_that_link_it() {
        let links = vec![
            ("a1".to_string(), vec!["b1".to_string(), "b2".to_string()]),
            ("a2".to_string(), vec!["b2".to_string(), "gone".to_string()]),
            ("a3".to_string(), Vec::new()),
            ("a1".to_string(), vec!["b1".to_string()]),
        ];
        let related = ["b1", "b2", "b3"].map(str::to_string).to_vec();
        assert_eq!(
            backfill_plan(&links, &related),
            vec![
                ("b1".to_string(), vec!["a1".to_string()]),
                ("b2".to_string(), vec!["a1".to_string(), "a2".to_string()]),
            ]
        );
        assert!(backfill_plan(&[], &related).is_empty());
    }

    #[test]
    fn a_relation_without_a_link_back_is_one_way() {
        let field = |option: Value| DatabaseField {
            id: "f".into(),
            name: "Items".into(),
            field_type: FIELD_TYPE_RELATION,
            primary: false,
            option,
            options_by_type: json!({}),
        };
        assert_eq!(
            other_side_of(&field(two_way_option("db", Some("x")))),
            Some("x")
        );
        assert_eq!(other_side_of(&field(two_way_option("db", None))), None);
        assert_eq!(
            other_side_of(&field(
                json!({"is_two_way": false, "reciprocal_field_id": "x"})
            )),
            None
        );
    }

    #[test]
    fn one_way_deletes_only_a_relation_that_links_back_to_this_field_of_this_database() {
        let found = |field_type: i64, option: Value| DatabaseField {
            id: "rf".into(),
            name: "Orders".into(),
            field_type,
            primary: false,
            option,
            options_by_type: json!({}),
        };
        let back = found(FIELD_TYPE_RELATION, two_way_option("db-a", Some("fa")));
        assert_eq!(why_not_the_link_back(&back, "db-a", "fa"), None);
        let unnamed = found(FIELD_TYPE_RELATION, two_way_option("db-a", None));
        assert_eq!(why_not_the_link_back(&unnamed, "db-a", "fa"), None);
        for (other, reason) in [
            (found(0, json!({})), "not a relation"),
            (
                found(FIELD_TYPE_RELATION, two_way_option("db-c", Some("fa"))),
                "a relation to database db-c, not to this one",
            ),
            (
                found(FIELD_TYPE_RELATION, two_way_option("db-a", Some("fx"))),
                "links back to field fx, not to this one",
            ),
        ] {
            let why = why_not_the_link_back(&other, "db-a", "fa").expect("kept");
            assert!(why.contains(reason), "{why}");
        }
    }

    #[test]
    fn the_name_on_the_other_side_is_the_given_one_or_that_of_the_field() {
        assert_eq!(
            reciprocal_name(Some(" Orders "), "Items").ok(),
            Some("Orders")
        );
        assert_eq!(reciprocal_name(None, "Items").ok(), Some("Items"));
        assert!(reciprocal_name(Some("  "), "Items").is_err());
        let taken = DatabaseField {
            id: "x".into(),
            name: "Orders".into(),
            field_type: 0,
            primary: false,
            option: json!({}),
            options_by_type: json!({}),
        };
        let fault = refuse_a_taken_name(std::slice::from_ref(&taken), "db-b", "orders", None)
            .expect_err("taken");
        assert!(fault.to_string().contains("--reciprocal-name"));
        assert!(refuse_a_taken_name(&[taken], "db-b", "Orders", Some("x")).is_ok());
    }
}
