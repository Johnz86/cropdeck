use eframe::egui;
use serde_json::{Map, Value, json};

use crate::pipelines::catalog::{FieldDescriptor, FieldKind, TaskDescriptor, VariantOption};

pub(super) fn edit_step_form(ui: &mut egui::Ui, task: &TaskDescriptor, step: &mut Value) -> bool {
    let Some(object) = step.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for field in &task.fields {
        changed |= edit_field(ui, field, object);
    }
    changed
}

fn edit_field(ui: &mut egui::Ui, field: &FieldDescriptor, object: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(&field.label);
        changed = match &field.kind {
            FieldKind::Integer { min, max } => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_i64)
                    .or_else(|| field.default.as_ref().and_then(Value::as_i64))
                    .unwrap_or(min.unwrap_or(0));
                let range = min.unwrap_or(i64::MIN)..=max.unwrap_or(i64::MAX);
                if ui
                    .add(egui::DragValue::new(&mut value).range(range))
                    .changed()
                {
                    object.insert(field.name.clone(), json!(value));
                    true
                } else {
                    false
                }
            }
            FieldKind::Number { min, max } => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_f64)
                    .or_else(|| field.default.as_ref().and_then(Value::as_f64))
                    .unwrap_or(min.unwrap_or(0.0));
                let range = min.unwrap_or(f64::MIN)..=max.unwrap_or(f64::MAX);
                if ui
                    .add(egui::DragValue::new(&mut value).range(range))
                    .changed()
                {
                    object.insert(field.name.clone(), json!(value));
                    true
                } else {
                    false
                }
            }
            FieldKind::Boolean => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_bool)
                    .or_else(|| field.default.as_ref().and_then(Value::as_bool))
                    .unwrap_or(false);
                if ui.checkbox(&mut value, "").changed() {
                    object.insert(field.name.clone(), json!(value));
                    true
                } else {
                    false
                }
            }
            FieldKind::Text {
                multiline,
                placeholder,
            } => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let hint = field
                    .default_hint
                    .as_deref()
                    .or(placeholder.as_deref())
                    .or_else(|| field.default.as_ref().and_then(Value::as_str))
                    .unwrap_or("");
                let response = if *multiline {
                    ui.add(
                        egui::TextEdit::multiline(&mut value)
                            .hint_text(hint)
                            .desired_rows(3),
                    )
                } else {
                    ui.add(egui::TextEdit::singleline(&mut value).hint_text(hint))
                };
                if response.changed() {
                    object.insert(field.name.clone(), json!(value));
                    true
                } else {
                    false
                }
            }
            FieldKind::Choice { options } => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_str)
                    .or_else(|| field.default.as_ref().and_then(Value::as_str))
                    .or_else(|| options.first().map(|option| option.value.as_str()))
                    .unwrap_or("")
                    .to_owned();
                let label = options
                    .iter()
                    .find(|option| option.value == value)
                    .map_or(value.as_str(), |option| option.label.as_str());
                let mut changed = false;
                egui::ComboBox::from_id_salt(&field.name)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for option in options {
                            changed |= ui
                                .selectable_value(&mut value, option.value.clone(), &option.label)
                                .changed();
                        }
                    });
                if changed {
                    object.insert(field.name.clone(), json!(value));
                    true
                } else {
                    false
                }
            }
            FieldKind::Point => {
                let mut x = object
                    .get(&field.name)
                    .and_then(|point| point["x"].as_u64())
                    .unwrap_or(0);
                let mut y = object
                    .get(&field.name)
                    .and_then(|point| point["y"].as_u64())
                    .unwrap_or(0);
                let x_changed = ui
                    .add(
                        egui::DragValue::new(&mut x)
                            .range(0..=u32::MAX as u64)
                            .prefix("x "),
                    )
                    .changed();
                let y_changed = ui
                    .add(
                        egui::DragValue::new(&mut y)
                            .range(0..=u32::MAX as u64)
                            .prefix("y "),
                    )
                    .changed();
                if x_changed || y_changed {
                    object.insert(field.name.clone(), json!({"x":x,"y":y}));
                    true
                } else {
                    false
                }
            }
            FieldKind::Variant { options } => {
                let mut value = object
                    .get(&field.name)
                    .and_then(Value::as_str)
                    .or_else(|| options.first().map(|option| option.value.as_str()))
                    .unwrap_or("")
                    .to_owned();
                let previous = value.clone();
                let label = options
                    .iter()
                    .find(|option| option.value == value)
                    .map_or(value.as_str(), |option| option.label.as_str());
                egui::ComboBox::from_id_salt(&field.name)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for option in options {
                            ui.selectable_value(&mut value, option.value.clone(), &option.label);
                        }
                    });
                if value != previous {
                    switch_variant(object, field, &previous, &value);
                    true
                } else {
                    false
                }
            }
        };
        if !field.required && object.contains_key(&field.name) && ui.small_button("Reset").clicked()
        {
            reset_field(object, field);
            changed = true;
        }
    });
    if let FieldKind::Variant { options } = &field.kind {
        let selected = object
            .get(&field.name)
            .and_then(Value::as_str)
            .or_else(|| options.first().map(|option| option.value.as_str()));
        if let Some(option) =
            selected.and_then(|selected| options.iter().find(|option| option.value == selected))
        {
            ui.indent(&field.name, |ui| {
                for nested in &option.fields {
                    changed |= edit_field(ui, nested, object);
                }
            });
        }
    }
    changed
}

fn switch_variant(object: &mut Map<String, Value>, field: &FieldDescriptor, old: &str, new: &str) {
    if let FieldKind::Variant { options } = &field.kind
        && let Some(option) = options.iter().find(|option| option.value == old)
    {
        for nested in &option.fields {
            object.remove(&nested.name);
        }
    }
    object.insert(field.name.clone(), json!(new));
    if let FieldKind::Variant { options } = &field.kind
        && let Some(option) = options.iter().find(|option| option.value == new)
    {
        add_variant_requirements(option, object);
    }
}

fn reset_field(object: &mut Map<String, Value>, field: &FieldDescriptor) {
    if let FieldKind::Variant { options } = &field.kind
        && let Some(current) = object.get(&field.name).and_then(Value::as_str)
        && let Some(option) = options.iter().find(|option| option.value == current)
    {
        for nested in &option.fields {
            object.remove(&nested.name);
        }
    }
    object.remove(&field.name);
}

pub(super) fn new_step(task: &TaskDescriptor) -> Value {
    let mut object = Map::new();
    object.insert(String::from("task"), json!(task.task));
    for field in &task.fields {
        add_required(field, &mut object);
    }
    Value::Object(object)
}

fn add_required(field: &FieldDescriptor, object: &mut Map<String, Value>) {
    if !field.required {
        return;
    }
    let value = field.default.clone().or_else(|| match &field.kind {
        FieldKind::Integer { min, .. } => Some(json!(min.unwrap_or(0))),
        FieldKind::Number { min, .. } => Some(json!(min.unwrap_or(0.0))),
        FieldKind::Boolean => Some(json!(false)),
        FieldKind::Text { .. } => Some(json!("")),
        FieldKind::Choice { options } => options.first().map(|option| json!(option.value)),
        FieldKind::Point => Some(json!({"x":0,"y":0})),
        FieldKind::Variant { options } => options.first().map(|option| {
            add_variant_requirements(option, object);
            json!(option.value)
        }),
    });
    if let Some(value) = value {
        object.insert(field.name.clone(), value);
    }
}

fn add_variant_requirements(option: &VariantOption, object: &mut Map<String, Value>) {
    for field in &option.fields {
        add_required(field, object);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipelines::catalog::FieldKind;

    #[test]
    fn new_step_uses_the_catalog_default_for_required_text() {
        let task = TaskDescriptor {
            task: String::from("save"),
            label: String::from("Save snapshot"),
            summary: String::new(),
            effect: crate::pipelines::catalog::TaskEffect::Snapshot,
            fields: vec![FieldDescriptor {
                name: String::from("suffix"),
                label: String::from("Suffix"),
                required: true,
                kind: FieldKind::Text {
                    multiline: false,
                    placeholder: None,
                },
                default: Some(json!("_snapshot")),
                default_hint: None,
            }],
        };

        assert_eq!(new_step(&task), json!({"task":"save","suffix":"_snapshot"}));
    }

    fn text_position(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(shape) if shape.galley.text() == text => {
                    Some(shape.visual_bounding_rect().center())
                }
                _other => None,
            })
    }

    fn click(position: egui::Pos2, pressed: bool) -> egui::RawInput {
        egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn choosing_an_option_updates_the_step() {
        let option = |value: &str| {
            serde_json::from_value(json!({"value": value, "label": value})).expect("option")
        };
        let field = FieldDescriptor {
            name: String::from("model"),
            label: String::from("Model"),
            required: false,
            kind: FieldKind::Choice {
                options: vec![option("general"), option("anime")],
            },
            default: Some(json!("general")),
            default_hint: None,
        };
        let context = egui::Context::default();
        let mut object = Map::new();
        let mut frame = |input| {
            let mut output = context.run_ui(input, |ui| {
                edit_field(ui, &field, &mut object);
            });
            output.textures_delta.clear();
            output
        };

        for label in ["general", "anime"] {
            let mut output = frame(egui::RawInput::default());
            for _settling in 0..3 {
                output = frame(egui::RawInput::default());
            }
            let position = text_position(&output, label).expect("label is visible");
            frame(click(position, true));
            frame(click(position, false));
        }

        assert_eq!(object.get("model"), Some(&json!("anime")));
    }

    #[test]
    fn switching_variants_removes_old_nested_fields() {
        let field = FieldDescriptor {
            name: String::from("mode"),
            label: String::from("Mode"),
            required: true,
            kind: FieldKind::Variant {
                options: vec![
                    VariantOption {
                        value: String::from("fit"),
                        label: String::from("Fit"),
                        fields: vec![FieldDescriptor {
                            name: String::from("allow_enlarge"),
                            label: String::from("Enlarge"),
                            required: false,
                            kind: FieldKind::Boolean,
                            default: None,
                            default_hint: None,
                        }],
                    },
                    VariantOption {
                        value: String::from("fill"),
                        label: String::from("Fill"),
                        fields: Vec::new(),
                    },
                ],
            },
            default: None,
            default_hint: None,
        };
        let mut step = json!({"mode":"fit","allow_enlarge":true,"task":"resize"});

        switch_variant(
            step.as_object_mut().expect("step object"),
            &field,
            "fit",
            "fill",
        );

        assert_eq!(step, json!({"mode":"fill","task":"resize"}));
    }

    #[test]
    fn switching_variants_adds_new_required_fields() {
        let field = FieldDescriptor {
            name: String::from("mode"),
            label: String::from("Mode"),
            required: true,
            kind: FieldKind::Variant {
                options: vec![
                    VariantOption {
                        value: String::from("first"),
                        label: String::from("First"),
                        fields: vec![FieldDescriptor {
                            name: String::from("old"),
                            label: String::from("Old"),
                            required: false,
                            kind: FieldKind::Boolean,
                            default: None,
                            default_hint: None,
                        }],
                    },
                    VariantOption {
                        value: String::from("second"),
                        label: String::from("Second"),
                        fields: vec![FieldDescriptor {
                            name: String::from("new"),
                            label: String::from("New"),
                            required: true,
                            kind: FieldKind::Integer {
                                min: Some(3),
                                max: Some(5),
                            },
                            default: None,
                            default_hint: None,
                        }],
                    },
                ],
            },
            default: None,
            default_hint: None,
        };
        let mut step = json!({"task":"custom","mode":"first","old":true});

        switch_variant(
            step.as_object_mut().expect("step object"),
            &field,
            "first",
            "second",
        );

        assert_eq!(step, json!({"task":"custom","mode":"second","new":3}));
        reset_field(step.as_object_mut().expect("step object"), &field);
        assert_eq!(step, json!({"task":"custom"}));
    }
}
