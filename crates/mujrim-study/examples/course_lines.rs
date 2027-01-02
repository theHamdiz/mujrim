//! Prints the lines of all courses for `scripts/check-courses.py`: course, side, line and moves.

fn main() {
    for course in mujrim_study::courses::all() {
        for line in &course.lines {
            println!(
                "{}|{}|{}|{}",
                course.id,
                course.side.as_str(),
                line.name,
                line.moves.join(" ")
            );
        }
    }
}
