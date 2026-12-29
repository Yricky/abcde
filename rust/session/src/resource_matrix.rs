use crate::{OpContext, Result, optional_text};
use abcde::{
    hap::HapArchive,
    resindex::{IdOffset, ResType, ResourceIndex, limit_key},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

struct Row {
    id: u32,
    name: String,
    kind: String,
    variants: Vec<(usize, IdOffset)>,
}
// Retain offsets, not decoded values. Rows are materialized on full fetch; the
// browser renders only the visible slice through its virtualized canvas.
pub(crate) struct Matrix {
    rows: Vec<Row>,
    query: Option<String>,
    matching: Vec<(usize, Vec<usize>)>,
}
impl Matrix {
    pub(crate) fn new(index: &ResourceIndex, ctx: &dyn OpContext) -> Result<Self> {
        let mut rows = Vec::<Row>::new();
        let mut lookup = HashMap::new();
        for group in 0..index.groups().len() {
            for mapping in index.mappings(group)? {
                ctx.check()?;
                let mapping = mapping?;
                let item = index.item(group, &mapping)?;
                let key = (item.id, item.file_name.clone());
                let slot = *lookup.entry(key).or_insert_with(|| {
                    rows.push(Row {
                        id: item.id,
                        name: item.file_name,
                        kind: item.res_type.name().to_lowercase(),
                        variants: Vec::new(),
                    });
                    rows.len() - 1
                });
                rows[slot].variants.push((group, mapping));
            }
        }
        Ok(Self {
            rows,
            query: None,
            matching: Vec::new(),
        })
    }
    pub(crate) fn all(
        &mut self,
        index: &ResourceIndex,
        hap: Option<&HapArchive>,
        request: &Value,
        ctx: &dyn OpContext,
    ) -> Result<Value> {
        let query = optional_text(request, "query")?.unwrap_or("");
        if self.query.as_deref() != Some(query) {
            let mut matching = Vec::new();
            for (r, row) in self.rows.iter().enumerate() {
                ctx.check()?;
                let mut variants = Vec::new();
                for (v, (group, mapping)) in row.variants.iter().enumerate() {
                    ctx.check()?;
                    // Compose filters individual variants by name OR rendered value.
                    if row.name.contains(query)
                        || index
                            .item(*group, mapping)?
                            .data()?
                            .as_string()
                            .contains(query)
                    {
                        variants.push(v);
                    }
                }
                if !variants.is_empty() {
                    matching.push((r, variants));
                }
            }
            self.matching = matching;
            self.query = Some(query.into());
        }
        let mut types = Vec::<String>::new();
        let mut counts = BTreeMap::<String, usize>::new();
        for (r, _) in &self.matching {
            let kind = &self.rows[*r].kind;
            if !counts.contains_key(kind) {
                types.push(kind.clone());
            }
            *counts.entry(kind.clone()).or_default() += 1;
        }
        let requested = optional_text(request, "type")?;
        let kind = requested
            .filter(|k| counts.contains_key(*k))
            .or_else(|| types.first().map(String::as_str))
            .unwrap_or("");
        let selected: Vec<_> = self
            .matching
            .iter()
            .filter(|(r, _)| self.rows[*r].kind == kind)
            .collect();
        let mut groups = Vec::<String>::new();
        for (r, variants) in &selected {
            for v in variants {
                let group = self.rows[*r].variants[*v].0;
                let key = limit_key(&index.groups()[group].key_params);
                if !groups.contains(&key) {
                    groups.push(key);
                }
            }
        }
        let module = hap
            .map(HapArchive::config)
            .transpose()?
            .flatten()
            .map(|c| c.module.name);
        let mut items = Vec::new();
        for (r, variants) in selected.iter() {
            let row = &self.rows[*r];
            let mut values = Vec::new();
            for v in variants {
                ctx.check()?;
                let (group, mapping) = &row.variants[*v];
                let item = index.item(*group, mapping)?;
                let value = item.data()?.as_string();
                let mut media = None;
                if item.res_type == ResType::MEDIA
                    && let (Some(hap), Some(module)) = (hap, module.as_deref())
                {
                    let association = item
                        .media_association(module, |path| hap.entries_named(path).count() == 1)?;
                    if association.status == abcde::resindex::MediaStatus::Found {
                        media = association
                            .path
                            .as_deref()
                            .and_then(|path| hap.entries_named(path).next())
                            .map(|e| e.index);
                    }
                }
                values.push(json!({"qualifier":item.limit_key,"value":value,"media_entry":media}));
            }
            items.push(json!({"id":row.id,"name":row.name,"variants":values}));
        }
        Ok(
            json!({"items":items,"total":selected.len(),"type":kind,"types":types,"counts":counts,"groups":groups}),
        )
    }
}
