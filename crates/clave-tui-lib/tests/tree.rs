//! Sidebar reordering against a real kernel: a move is a kernel mutation, so every check here reads the
//! order back out of the registry rather than out of the client that made the move.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_lang::read;
use clave_tui_lib::{
    lisp,
    ui::sidebar::{self, Tree},
};
use iroh::{
    Endpoint,
    endpoint::{Connection, presets},
};
use std::path::Path;
use tokio::task::LocalSet;

/// Three minds and nothing else: the order under test is about placement, not about transcripts.
// r[verify tui.tree-order]
const MINDS: &str = r#"(begin (let minds {"aaaaaaaa" {label "Alpha" transcript ()}
                                           "bbbbbbbb" {label "Bravo" transcript ()}
                                           "cccccccc" {label "Charlie" transcript ()}}) 'ok)"#;

/// Somebody's own sidebar, with a second group so outdenting and indenting have somewhere to go.
// r[verify tui.tree-order]
const SIDEBAR: &str = r#"(begin (let tui/sidebar (fn ()
  (list (list 'group "minds" "Minds" (map (fn (id) (list 'chat id (tui/label id))) (keys minds)))
        (list 'group "archive" "Archive" '())))) 'ok)"#;

// r[verify tui.tree-order]
const BASE: &str = r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "bbbbbbbb" "Bravo") (chat "cccccccc" "Charlie"))) (group "archive" "Archive" ()))"#;

/// A kernel with the terminal's hooks and the order bundle installed, and a client holding the connection.
// r[verify tui.tree-order]
async fn boot(dir: &Path) -> (Kernel, Endpoint, Connection) {
    let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir)
        .await
        .unwrap();
    let client = Endpoint::bind(presets::N0).await.unwrap();
    let conn = wire::connect(&client, kernel.addr()).await.unwrap();
    // The order bundle arrives through the ordinary installer, never by evaluating tree.cl again: a second
    // evaluation would reset a saved order and hide whether the installed bundle is the one being tested.
    lisp::install(&conn).await.unwrap();
    wire::once(&conn, Op::Eval, MINDS.as_bytes()).await.unwrap();
    wire::once(&conn, Op::Eval, SIDEBAR.as_bytes())
        .await
        .unwrap();
    (kernel, client, conn)
}

// r[verify tui.tree-order]
async fn run(conn: &Connection, op: Op, form: &str) -> Result<String, String> {
    let bytes = wire::once(conn, op, form.as_bytes()).await?;
    Ok(String::from_utf8(bytes).unwrap())
}

/// The tree as a client sees it now, with the selection placed where the test wants to move from.
// r[verify tui.tree-order]
async fn tree(conn: &Connection, select: Option<&str>, steps: isize) -> Tree {
    let value = read(&run(conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap()).unwrap();
    let mut tree = Tree::default();
    tree.update(sidebar::read(&value));
    if let Some(mind) = select {
        tree.select(mind);
    }
    tree.step(steps);
    tree
}

// r[verify tui.tree-order]
#[tokio::test(flavor = "current_thread")]
async fn each_direction_moves_one_row_and_the_saved_order_is_what_every_client_reads() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let (kernel, _client, conn) = boot(dir.path()).await;
            // Nothing is saved yet, so the composed sidebar is exactly the operator's own.
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                BASE
            );

            // J: down one place among its siblings.
            let form = tree(&conn, Some("aaaaaaaa"), 0)
                .await
                .reorder_form('J')
                .unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "bbbbbbbb" "Bravo") (chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie"))) (group "archive" "Archive" ()))"#
            );

            // K: back up again, leaving the tree it started from.
            let form = tree(&conn, Some("aaaaaaaa"), 0)
                .await
                .reorder_form('K')
                .unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                BASE
            );

            // H: out of its group, landing directly after it.
            let form = tree(&conn, Some("bbbbbbbb"), 0)
                .await
                .reorder_form('H')
                .unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie"))) (chat "bbbbbbbb" "Bravo") (group "archive" "Archive" ()))"#
            );

            // A group moves on the same keys a chat does: the archive steps above the outdented chat, which
            // is also what puts a group directly above it for L to enter.
            let view = tree(&conn, None, 4).await;
            assert_eq!(
                view.selected(),
                Some(&sidebar::Selection::Group("archive".into()))
            );
            run(&conn, Op::Eval, &view.reorder_form('K').unwrap())
                .await
                .unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie"))) (group "archive" "Archive" ()) (chat "bbbbbbbb" "Bravo"))"#
            );

            // L: into the group above, at its end.
            let view = tree(&conn, None, 3).await;
            assert_eq!(
                view.selected(),
                Some(&sidebar::Selection::Group("archive".into()))
            );
            let form = view.reorder_form('L').unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            let moved = r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie") (group "archive" "Archive" ()))) (chat "bbbbbbbb" "Bravo"))"#;
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                moved,
                "an empty group indented into the row above it is no longer a root"
            );
            // The whole arrangement is saved, labels excluded.
            assert_eq!(
                run(&conn, Op::Query, "tui/order").await.unwrap(),
                r#"((group "minds" ((chat "aaaaaaaa") (chat "cccccccc") (group "archive" ()))) (chat "bbbbbbbb"))"#
            );

            // r[tui.tree-order]: a client that never made a move reads the same arrangement.
            let other = Endpoint::bind(presets::N0).await.unwrap();
            let observer = wire::connect(&other, kernel.addr()).await.unwrap();
            assert_eq!(
                run(&observer, Op::Query, "(tui/ordered-sidebar)")
                    .await
                    .unwrap(),
                moved
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.tree-order]
#[tokio::test(flavor = "current_thread")]
async fn a_mind_discovered_after_the_order_was_saved_appears_inside_its_group() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let (kernel, _client, conn) = boot(dir.path()).await;
            let form = tree(&conn, Some("cccccccc"), 0)
                .await
                .reorder_form('K')
                .unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            // The order names three minds; the registry is about to hold four.
            run(
                &conn,
                Op::Eval,
                r#"(begin (let minds (assoc minds "dddddddd" {label "Delta" transcript ()})) 'ok)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie") (chat "bbbbbbbb" "Bravo") (chat "dddddddd" "Delta"))) (group "archive" "Archive" ()))"#,
                "a saved order places what it names and lets the rest follow"
            );
            // A mind that stops existing leaves the order rather than faulting it.
            run(
                &conn,
                Op::Eval,
                r#"(begin (let minds {"aaaaaaaa" {label "Alpha" transcript ()} "bbbbbbbb" {label "Bravo" transcript ()}}) 'ok)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "bbbbbbbb" "Bravo"))) (group "archive" "Archive" ()))"#
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.tree-order]
#[tokio::test(flavor = "current_thread")]
async fn a_move_computed_against_a_tree_that_has_moved_on_is_refused_and_writes_nothing() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let (kernel, _client, conn) = boot(dir.path()).await;
            // Two clients read the same tree and both decide to move a row in it.
            let first = tree(&conn, Some("aaaaaaaa"), 0)
                .await
                .reorder_form('J')
                .unwrap();
            let second = tree(&conn, Some("cccccccc"), 0)
                .await
                .reorder_form('K')
                .unwrap();
            run(&conn, Op::Eval, &first).await.unwrap();
            let saved = run(&conn, Op::Query, "tui/order").await.unwrap();
            let refused = run(&conn, Op::Eval, &second).await;
            assert!(refused.is_err(), "{refused:?}");
            assert_eq!(
                run(&conn, Op::Query, "tui/order").await.unwrap(),
                saved,
                "the loser of the race leaves the winner's order intact"
            );
            // The same is true of a row that merely appeared: the mover never saw it.
            let stale = tree(&conn, Some("bbbbbbbb"), 0)
                .await
                .reorder_form('J')
                .unwrap();
            run(
                &conn,
                Op::Eval,
                r#"(begin (let minds (assoc minds "dddddddd" {label "Delta" transcript ()})) 'ok)"#,
            )
            .await
            .unwrap();
            assert!(run(&conn, Op::Eval, &stale).await.is_err());
            assert_eq!(run(&conn, Op::Query, "tui/order").await.unwrap(), saved);
            // A move is a mutation, so a read-only subscription cannot make one either.
            let live = tree(&conn, Some("bbbbbbbb"), 0)
                .await
                .reorder_form('J')
                .unwrap();
            assert!(run(&conn, Op::Query, &live).await.is_err());
            run(&conn, Op::Eval, &live).await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.tree-order]
#[tokio::test(flavor = "current_thread")]
async fn a_replaced_sidebar_keeps_the_saved_order_and_supplies_the_new_labels() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let (kernel, _client, conn) = boot(dir.path()).await;
            let form = tree(&conn, Some("cccccccc"), 0)
                .await
                .reorder_form('K')
                .unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
            // The operator upgrades their sidebar: new labels, a new group, the archive gone.
            run(
                &conn,
                Op::Eval,
                r#"(begin (let tui/sidebar (fn ()
                     (list (list 'group "minds" "Minds" (map (fn (id) (list 'chat id (tui/join "* " (tui/label id)))) (keys minds)))
                           (list 'group "drafts" "Drafts" '())))) 'ok)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "* Alpha") (chat "cccccccc" "* Charlie") (chat "bbbbbbbb" "* Bravo"))) (group "drafts" "Drafts" ()))"#,
                "placement is saved, presentation is still the sidebar's to decide"
            );
            // The stock sidebar is untouched by any of this and still answers on its own.
            assert_eq!(
                run(&conn, Op::Query, "(tui/sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "* Alpha") (chat "bbbbbbbb" "* Bravo") (chat "cccccccc" "* Charlie"))) (group "drafts" "Drafts" ()))"#
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.tree-order]
#[tokio::test(flavor = "current_thread")]
async fn a_group_the_sidebar_stops_offering_leaves_its_rows_where_it_was() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let (kernel, _client, conn) = boot(dir.path()).await;
            // Put one chat inside the archive: out of its group, past it, then into it.
            for (select, direction) in [("bbbbbbbb", 'H'), ("bbbbbbbb", 'J'), ("bbbbbbbb", 'L')] {
                let form = tree(&conn, Some(select), 0)
                    .await
                    .reorder_form(direction)
                    .unwrap();
                run(&conn, Op::Eval, &form).await.unwrap();
            }
            assert_eq!(
                run(&conn, Op::Query, "tui/order").await.unwrap(),
                r#"((group "minds" ((chat "aaaaaaaa") (chat "cccccccc"))) (group "archive" ((chat "bbbbbbbb"))))"#
            );
            // The sidebar stops offering the archive. The mind it held has not stopped existing.
            run(
                &conn,
                Op::Eval,
                r#"(begin (let tui/sidebar (fn ()
                     (list (list 'group "minds" "Minds" (map (fn (id) (list 'chat id (tui/label id))) (keys minds)))))) 'ok)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(),
                r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "cccccccc" "Charlie"))) (chat "bbbbbbbb" "Bravo"))"#,
                "a row is not lost because the group it was filed under went away"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

/// Indenting into a collapsed group must not cost the cursor the row it just moved.
// r[verify tui.tree-order]
#[test]
fn a_selection_that_lands_inside_a_collapsed_group_keeps_it_and_opens_the_group() {
    let mut tree = Tree::default();
    tree.update(sidebar::read(
        &read(
            r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha")))  (chat "bbbbbbbb" "Bravo"))"#,
        )
        .unwrap(),
    ));
    tree.toggle();
    tree.select("bbbbbbbb");
    assert_eq!(tree.rows().len(), 3, "the group is collapsed");
    // The move lands, and the sidebar watch delivers the tree it produced.
    tree.update(sidebar::read(
        &read(r#"((group "minds" "Minds" ((chat "aaaaaaaa" "Alpha") (chat "bbbbbbbb" "Bravo"))))"#)
            .unwrap(),
    ));
    assert_eq!(tree.chat(), Some("bbbbbbbb"));
    assert_eq!(
        tree.rows().len(),
        4,
        "the group the selection moved into is open"
    );
}

/// A keystroke at an edge of the tree has nothing to write.
// r[verify tui.tree-order]
#[test]
fn a_move_with_nowhere_to_go_produces_no_mutation() {
    let value = read(BASE).unwrap();
    let mut tree = Tree::default();
    tree.update(sidebar::read(&value));
    for (mind, direction) in [
        // The first child cannot rise, the last cannot fall, and neither can leave a root group.
        ("aaaaaaaa", 'K'),
        ("cccccccc", 'J'),
        ("aaaaaaaa", 'L'),
        ("bbbbbbbb", 'L'),
        ("bbbbbbbb", 'q'),
    ] {
        tree.select(mind);
        assert_eq!(tree.reorder_form(direction), None, "{mind} {direction}");
    }
    // A root row has no group to leave and nothing above it to enter.
    tree.step(-99);
    assert_eq!(
        tree.selected(),
        Some(&sidebar::Selection::Group("minds".into()))
    );
    assert_eq!(tree.reorder_form('H'), None);
    assert_eq!(tree.reorder_form('L'), None);
    // A selection the tree does not hold is not a move either.
    tree.select("zzzzzzzz");
    assert_eq!(tree.reorder_form('J'), None);
    // A group selected above a group can still take it in.
    tree.step(99);
    assert_eq!(tree.selected(), Some(&sidebar::Selection::NewMind));
    assert!(tree.reorder_form('L').is_none());
    tree.step(-1);
    assert!(tree.reorder_form('L').is_some());
}

/// Direct-child labels are what a selected group shows in place of a transcript.
// r[verify tui.tree-order]
#[test]
fn a_group_previews_the_labels_of_its_direct_children() {
    let mut tree = Tree::default();
    tree.update(sidebar::read(&read(BASE).unwrap()));
    assert_eq!(
        tree.group_preview("minds"),
        vec!["Alpha", "Bravo", "Charlie"]
    );
    assert!(tree.group_preview("archive").is_empty());
    assert!(tree.group_preview("gone").is_empty());
}

// r[verify tui.sidebar-metadata]
// r[verify tui.tool-renderer]
#[tokio::test(flavor = "current_thread")]
async fn stock_sidebar_reads_hidden_transcript_fields_independently_and_moves_persist() {
    LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&endpoint, kernel.addr()).await.unwrap();
        lisp::install(&conn).await.unwrap();
        run(&conn, Op::Eval, r#"(let minds {"aaaaaaaa" {transcript (("meta0001" 1 sidebar {name "Old" group ("Lab") position 5}) ("meta0002" 2 sidebar {name "Alder"}))}
            "bbbbbbbb" {transcript (("meta0003" 3 sidebar {name "Bee" group ("Lab") position 1}))}})"#).await.unwrap();
        let initial = r#"((group "(\"Lab\")" "Lab" ((chat "bbbbbbbb" "Bee") (chat "aaaaaaaa" "Alder"))))"#;
        assert_eq!(run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(), initial);
        assert_eq!(run(&conn, Op::Query, r#"(tui/render-event "aaaaaaaa" "meta0001")"#).await.unwrap(), "false");
        let form = tree(&conn, Some("aaaaaaaa"), 0).await.reorder_form('K').unwrap();
        run(&conn, Op::Eval, &form).await.unwrap();
        assert_eq!(run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(), r#"((group "(\"Lab\")" "Lab" ((chat "aaaaaaaa" "Alder") (chat "bbbbbbbb" "Bee"))))"#);
        assert_eq!(run(&conn, Op::Query, r#"(get (last (tui/transcript "aaaaaaaa")) 2)"#).await.unwrap(), "sidebar");
        assert!(run(&conn, Op::Eval, &form).await.is_err());
        assert_eq!(
            run(&conn, Op::Query, r#"(first (last (tui/transcript "bbbbbbbb")))"#).await.unwrap(),
            r#""meta0003""#,
            "moving one chat between distinct positions leaves its neighbor's history untouched"
        );
        for direction in ['H', 'L'] {
            let form = tree(&conn, Some("aaaaaaaa"), 0).await.reorder_form(direction).unwrap();
            run(&conn, Op::Eval, &form).await.unwrap();
        }
        assert_eq!(run(&conn, Op::Query, "(tui/ordered-sidebar)").await.unwrap(), initial);
        kernel.shutdown().await.unwrap();
    }).await;
}
