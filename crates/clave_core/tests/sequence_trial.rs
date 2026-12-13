use clave_core::{PRELUDE, Session, Value, print};
use futures::executor::block_on;

// r[verify prelude.sequences]
#[test]
fn list_combinators_keep_order_and_work_after_gc() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.unwrap();
        session.submit("(gc)").await.unwrap();

        let value = session
            .submit(
                "(do
                   (let squares (map (fn (x) (* x x)) '(1 2 3 4 5)))
                   (let selected (filter (fn (x) (> x 8)) squares))
                   (list squares selected (reduce + 0 selected)
                         (reduce (fn (acc x) (+ (* acc 10) x)) 0 '(1 2 3))
                         (reverse selected)))",
            )
            .await
            .unwrap();
        assert_eq!(print(&value), "((1 4 9 16 25) (9 16 25) 50 123 (25 16 9))");
    });
}

// r[verify prelude.sequences]
#[test]
fn empty_lists_skip_callbacks() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.unwrap();
        let value = session
            .submit(
                "(do
                   (let unused (fn (& args) missing))
                   (list (map unused '()) (filter unused '())
                         (reduce unused 'seed '()) (reverse '())))",
            )
            .await
            .unwrap();
        assert_eq!(print(&value), "(() () seed ())");
    });
}

// r[verify prelude.sequences]
#[test]
fn large_lists_fit_the_evaluation_depth_budget() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.unwrap();
        let result = session
            .submit(
                "(do
                   (let ascending (fn (n acc)
                     (cond ((= n 0) acc)
                           (true (ascending (- n 1) (cons n acc))))))
                   (let numbers (ascending 1024 '()))
                   (reduce + 0 (filter (fn (x) (> x 1000)) (map (+ 1) numbers))))",
            )
            .await
            .unwrap();
        assert_eq!(result, Value::num(25325.0));
    });
}

// r[verify prelude.sequences]
#[test]
fn list_length_and_member_report_attendance_after_gc() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.unwrap();
        session.submit("(gc)").await.unwrap();

        let result = session
            .submit(
                "(do
                   (let attendees '(ada lin ada mo))
                   (list (length attendees) (length '())
                         (member 'ada attendees) (member 'mo attendees)
                         (member 'zoe attendees) (member 'ada '())
                         (if (member 'ada attendees) 'yes 'no)
                         (if (member 'zoe attendees) 'yes 'no)))",
            )
            .await
            .unwrap();
        assert_eq!(
            print(&result),
            "(4 0 (ada lin ada mo) (mo) false false yes no)"
        );
    });
}
