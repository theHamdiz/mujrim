# Courses

Write a course in Mujrim and give it to one student, whose computer alone can open it, or to
everyone who has Mujrim. You find all of this under Learn, Courses.

## Write one

Type a title and press **Write a course**. A course has chapters, and a chapter has steps:

| | |
|---|---|
| **Text** | A position with your words, arrows and circles |
| **Line** | Moves with comments, signs and variations. You can ask for it from memory |
| **Exercise** | The student finds the moves. You choose the number of tries and write the hints |
| **Question** | Answers to choose from, each with what you say to it |

- Play the moves on the board. Another move in the same position becomes a variation.
- In an exercise a variation is another good answer. Give a move `?` and it is a mistake you expect:
  your comment to it is what the student reads after playing it.
- Draw arrows and circles with the right mouse button. They stay with the position.
- **A puzzle** adds one of the puzzles in the app. **From Analysis** takes over the moves of your
  Analysis board. **Make a course of a study** turns every chapter of a study into steps.
- **See it as a student** shows what your students get.

Your work is saved while you type.

## Give it to a student

1. Your student opens Learn, Courses, My key, copies the key and sends it to you. The key is no
   secret: it can only lock files, not open them.
2. You open the course, press **Give**, type their name, put in their key and make the file.
3. You send them the `.mjr` file, and they open it with **Open a course file…**

Each file holds one course, for one student, signed by you. The student sees their own name and your
fingerprint on every page. When you make a new edition, the student opens the new file and goes on where
they were.

Before the first course compare fingerprints with your student, over the phone for example. They are
the short rows of letters under My key, and show that nobody swapped the key on the way.

## Give it to everyone

Under **Give** choose **Anyone with Mujrim**. This makes one file for any number of people. It opens in
Mujrim on every computer, without a key, and in no other program. It is signed by you, and every page
shows your name and fingerprint.

This is not as safe as a file for one student. The key for it is in every Mujrim, and Mujrim is open
source, so somebody skilled can get the course out. And everyone who has the file can pass it on. For a
course that you sell, make a file for each student.

## A new computer

The key is made at random on the first use and belongs to one computer. Write down the **recovery
code** under My key. After a new system or on a new computer, type it in once and the same key is
back, with every course you got. Without the code the author has to make the files again.

Keep the code to yourself. Whoever has it can open your courses.

## How safe is it?

- The file is encrypted with ChaCha20-Poly1305. Its key is locked with X25519 and ML-KEM-768
  together, so both would have to be broken. ML-KEM is the NIST standard against quantum computers.
- The signature is Ed25519 and ML-DSA-65 together, and lies inside the encryption.
- The code for this is written in Rust and open, in
  [mujrim-locker](https://github.com/theHamdiz/mujrim/tree/main/crates/mujrim-locker). It builds on
  the libraries of RustCrypto. Nobody independent has audited their post-quantum parts yet, or ours.
- No file can stop a student from copying what they see. They can photograph the screen or write the
  moves down. That is why the name of the student stands on every page.

## From scripts

```sh
mujrim-tooling agent call app.courses.key
mujrim-tooling agent call app.courses.list --pretty
mujrim-tooling agent describe app.courses.step --pretty
```

`app.courses` writes, changes and gives courses; `app.courses.give` with `"everyone": true` makes the
file for everyone. The recovery code never comes out of it, and the solutions of a course you got do not
either.
