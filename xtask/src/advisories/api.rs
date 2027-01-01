// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reading the repository's security advisories through the GitHub CLI.

use std::ffi::OsString;

use color_eyre::{
    eyre::{bail, Context},
    Result,
};
use duct::cmd;
use serde_json::Value;

/// The list of published advisories. Reading it needs no permission.
const PUBLISHED_ENDPOINT: &str =
    "repos/fredsystems/freminal/security-advisories?per_page=100&state=published";

/// Where the advisories come from.
pub trait AdvisoryApi {
    /// Every published advisory, each as the object the API returned.
    ///
    /// # Errors
    ///
    /// Returns an error when the list cannot be read in full.
    fn published(&self) -> Result<Vec<Value>>;
}

/// [`AdvisoryApi`] through `gh api`.
#[derive(Clone, Debug)]
pub struct GhApi {
    /// The program to run.
    program: OsString,
    /// Arguments that precede `gh`'s own.
    leading_args: Vec<OsString>,
}

impl GhApi {
    /// Use the `gh` on `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            program: OsString::from("gh"),
            leading_args: Vec::new(),
        }
    }
}

impl AdvisoryApi for GhApi {
    fn published(&self) -> Result<Vec<Value>> {
        // `--slurp` wraps the pages in one array; without it `--paginate`
        // prints one array after another, which is not a JSON document.
        let args = self.leading_args.iter().cloned().chain(
            ["api", "--paginate", "--slurp", PUBLISHED_ENDPOINT]
                .into_iter()
                .map(OsString::from),
        );
        let output = cmd(&self.program, args)
            .stdout_capture()
            .stderr_capture()
            .unchecked()
            .run()
            .wrap_err_with(|| format!("failed to run {}", self.program.to_string_lossy()))?;
        if !output.status.success() {
            bail!(
                "`gh api` failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        flatten_pages(&output.stdout)
    }
}

/// The objects of an array of pages, each an array of objects.
fn flatten_pages(bytes: &[u8]) -> Result<Vec<Value>> {
    let document: Value =
        serde_json::from_slice(bytes).wrap_err("`gh api` did not print a JSON document")?;
    let Value::Array(pages) = document else {
        bail!("`gh api` did not print an array of pages");
    };
    let mut advisories = Vec::new();
    for page in pages {
        let Value::Array(items) = page else {
            bail!("a page printed by `gh api` is not an array");
        };
        for item in items {
            if !item.is_object() {
                bail!("an advisory printed by `gh api` is not an object");
            }
            advisories.push(item);
        }
    }
    Ok(advisories)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_program_is_gh() {
        let api = GhApi::new();
        assert_eq!(api.program, "gh");
        assert_eq!(api.leading_args, Vec::<OsString>::new());
    }

    #[test]
    fn a_document_of_the_wrong_shape_is_an_error_not_an_empty_list() {
        for bad in [
            "",
            "{}",
            "null",
            "\"x\"",
            "[{}]",
            "[[1]]",
            "[[{}], {}]",
            "[[null]]",
            "[[]] [[]]",
        ] {
            assert!(flatten_pages(bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert_eq!(flatten_pages(b"[[]]").unwrap(), Vec::<Value>::new());
    }

    /// Tests that run a stub script. The script is read by `bash` rather than
    /// executed itself: executing a file just written can fail with "text file
    /// busy" while another test's child still holds it open for writing.
    #[cfg(unix)]
    mod stub {
        use std::fs;

        use super::*;

        fn stub(body: &str) -> (tempfile::TempDir, GhApi) {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let script = dir.path().join("gh");
            fs::write(&script, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
            let api = GhApi {
                program: OsString::from("bash"),
                leading_args: vec![script.into_os_string()],
            };
            (dir, api)
        }

        #[test]
        fn two_pages_are_flattened_and_gh_is_asked_for_every_page() {
            let (dir, api) = stub(
                "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n\
                 echo '[[{\"ghsa_id\":\"a\"},{\"ghsa_id\":\"b\"}],[{\"ghsa_id\":\"c\"}]]'",
            );
            let ids: Vec<Value> = api
                .published()
                .unwrap()
                .into_iter()
                .map(|advisory| advisory["ghsa_id"].clone())
                .collect();
            assert_eq!(ids, ["a", "b", "c"]);
            assert_eq!(
                fs::read_to_string(dir.path().join("args")).unwrap(),
                format!("api\n--paginate\n--slurp\n{PUBLISHED_ENDPOINT}\n")
            );
        }

        #[test]
        fn a_failure_carries_what_gh_wrote_to_stderr() {
            let (_dir, api) = stub("echo '[[]]'\necho 'HTTP 403: rate limited' >&2\nexit 1");
            let error = api.published().unwrap_err().to_string();
            assert!(error.contains("HTTP 403: rate limited"), "{error}");
        }

        #[test]
        fn output_that_is_not_json_is_an_error() {
            let (_dir, api) = stub("echo 'not json'");
            let error = api.published().unwrap_err().to_string();
            assert!(error.contains("JSON"), "{error}");
        }

        #[test]
        fn output_of_the_wrong_shape_is_an_error() {
            let (_dir, api) = stub("echo '{\"message\":\"Not Found\"}'");
            let error = api.published().unwrap_err().to_string();
            assert!(error.contains("array of pages"), "{error}");
        }

        #[test]
        fn a_program_that_cannot_be_run_is_an_error() {
            let (dir, _) = stub("");
            let api = GhApi {
                program: dir.path().join("absent").into_os_string(),
                leading_args: Vec::new(),
            };
            assert!(api.published().is_err());
        }
    }
}
