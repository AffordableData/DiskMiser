use super::*;

const ROOT: &str = r"D:\$Recycle.Bin";

fn payload(name: &str) -> PathBuf {
    Path::new(ROOT).join("S-1-5-21-999").join(name)
}

fn fixture() -> Vec<Row> {
    ["keep.txt", "old.zip", "folder"]
        .into_iter()
        .enumerate()
        .map(|(idx, name)| {
            let entry = TrashItem {
                id: payload(&format!("$R{idx}")).into_os_string(),
                name: name.into(),
                original_parent: PathBuf::from(r"D:\projects"),
                time_deleted: 1_500_000_000 + idx as i64,
            };
            let path = entry.original_path().display().to_string();
            Row {
                entry,
                search: path.to_lowercase(),
                path,
                size: Some(idx as u64 + 1),
                folder: idx == 2,
                checked: false,
            }
        })
        .collect()
}

#[test]
fn preselection_only_for_exact_whole_items() {
    let mut review = Review {
        bin: ROOT.into(),
        ..Default::default()
    };
    for targets in [
        vec![ROOT.into()],
        vec![payload("$R2").join("child.txt")],
        vec![payload("$R1"), payload("$I2")],
        vec![payload("$R1"), payload("$Rmissing")],
        vec![payload("desktop.ini")],
    ] {
        review.targets = targets;
        review.loaded(Ok(fixture()));
        assert!(review.rows.iter().all(|r| !r.checked));
    }
    review.targets = vec![payload("$R0"), payload("$R1")];
    review.loaded(Ok(fixture()));
    assert_eq!(review.rows.iter().filter(|r| r.checked).count(), 2);
    assert_eq!(review.rows[0].entry.name, "old.zip");
    assert!(!review.rows[2].checked);
    review.loaded(Ok(fixture()));
    assert!(review.rows.iter().all(|r| !r.checked));
}

#[test]
fn review_shows_every_checked_path_even_when_filtered_and_requires_confirmation() {
    let mut review = Review {
        bin: ROOT.into(),
        ..Default::default()
    };
    review.loaded(Ok(fixture()));
    let mut app = App {
        dialog: Some(Dialog::Bin(Box::new(review))),
        ..Default::default()
    };
    let ctx = Context::default();
    theme::configure(&ctx);
    let frame = |app: &mut App, events| {
        ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 620.))),
                ..Default::default()
            },
            |ctx| app.dialogs(ctx),
        )
    };
    let locate = |app: &mut App, target: &str| {
        for _ in 0..4 {
            frame(app, vec![]);
        }
        let output = frame(app, vec![]);
        output.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(text) if text.galley.text().contains(target) => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
    };
    let click = |app: &mut App, name: &str| {
        let pos = locate(app, name).unwrap_or_else(|| panic!("Missing {name}"));
        assert!(ctx.content_rect().contains(pos), "Off-screen {name}");
        frame(app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                }],
            );
        }
    };
    click(&mut app, "old.zip");
    click(&mut app, "folder");
    let Some(Dialog::Bin(review)) = app.dialog.as_mut() else {
        panic!()
    };
    review.filter = "old.zip".into();
    assert!(locate(&mut app, "1 hidden by search").is_some());
    click(&mut app, "Review deletion");
    assert!(locate(&mut app, r"D:\projects\old.zip").is_some());
    assert!(locate(&mut app, r"D:\projects\folder").is_some());
    assert!(locate(&mut app, "keep.txt").is_none());
    assert!(matches!(&app.dialog, Some(Dialog::Bin(b)) if b.confirming && !b.acknowledged));
    click(&mut app, "I reviewed these items");
    assert!(matches!(&app.dialog, Some(Dialog::Bin(b)) if b.acknowledged));
    click(&mut app, "Back");
    assert!(matches!(&app.dialog, Some(Dialog::Bin(b)) if !b.confirming && !b.acknowledged));
    click(&mut app, "Cancel");
    assert!(app.dialog.is_none());
    assert_eq!(app.operations.active(), 0);
}
