// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reading the repository's security advisories through the GitHub CLI.

use std::{ffi::OsString, fmt};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use duct::cmd;
use regex::Regex;
use serde_json::{json, Value};

use crate::changelog::schema::ADVISORY_PATTERN;

/// The repository's advisories; one advisory is at this path followed by `/`
/// and its id.
const ADVISORIES_ENDPOINT: &str = "repos/fredsystems/freminal/security-advisories";

/// The list of published advisories. Reading it needs no permission.
const PUBLISHED_ENDPOINT: &str =
    "repos/fredsystems/freminal/security-advisories?per_page=100&state=published";

/// The releases by tag; one release is at this path followed by `/` and its tag.
const RELEASE_ENDPOINT: &str = "repos/fredsystems/freminal/releases/tags";

/// What GitHub holds under a release tag.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Release {
    /// A release of that tag that is not a draft.
    Published,
    /// A draft, which is not out.
    Draft,
    /// A release of another tag.
    OtherTag(String),
}

/// Where the advisories come from.
pub trait AdvisoryApi {
    /// Every published advisory, each as the object the API returned.
    ///
    /// # Errors
    ///
    /// Returns an error when the list cannot be read in full.
    fn published(&self) -> Result<Vec<Value>>;

    /// The advisory `id`, read on its own.
    ///
    /// # Errors
    ///
    /// Returns an error, naming `id`, when it cannot be read.
    fn advisory(&self, id: &str) -> Result<Value>;

    /// Replace the whole `vulnerabilities` array of the advisory `id`, and
    /// nothing else of it.
    ///
    /// # Errors
    ///
    /// Returns an error, naming `id`, when the write is not accepted.
    fn set_vulnerabilities(&self, id: &str, vulnerabilities: &[Value]) -> Result<()>;

    /// Whether the release `tag` is out.
    ///
    /// # Errors
    ///
    /// Returns an error, naming `tag`, when there is no such release or it
    /// cannot be read.
    fn release_is_published(&self, tag: &str) -> Result<Release>;
}

/// The environment variable holding a token for reading the release.
const RELEASE_TOKEN_VARIABLE: &str = "RELEASE_READ_TOKEN";

/// A token. It is never shown.
#[derive(Clone)]
struct Token(OsString);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(redacted)")
    }
}

impl Token {
    /// The token in `value`; an empty one counts as unset.
    fn from_value(value: Option<OsString>) -> Option<Self> {
        value.filter(|value| !value.is_empty()).map(Self)
    }

    /// `text` without the token, should a program have echoed it.
    fn redact(&self, text: &str) -> String {
        text.replace(&*self.0.to_string_lossy(), "[redacted]")
    }
}

/// [`AdvisoryApi`] through `gh api`.
#[derive(Clone, Debug)]
pub struct GhApi {
    /// The program to run.
    program: OsString,
    /// Arguments that precede `gh`'s own.
    leading_args: Vec<OsString>,
    /// Used to read the release, in place of the inherited `GH_TOKEN`. The
    /// token that writes advisories need not be able to read releases.
    release_token: Option<Token>,
}

impl GhApi {
    /// Use the `gh` on `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            program: OsString::from("gh"),
            leading_args: Vec::new(),
            release_token: Token::from_value(std::env::var_os(RELEASE_TOKEN_VARIABLE)),
        }
    }

    /// Run the stub `script` with `bash` in place of `gh`.
    #[cfg(all(test, unix))]
    #[must_use]
    pub fn stubbed(script: &std::path::Path) -> Self {
        Self {
            program: OsString::from("bash"),
            leading_args: vec![script.as_os_str().to_owned()],
            release_token: None,
        }
    }

    /// Run `gh` with `args`, giving it `input` on stdin, and return what it
    /// printed. A non-zero exit is an error holding what it wrote to stderr.
    /// `token`, when given, is its `GH_TOKEN`; otherwise it inherits one.
    fn gh(&self, args: &[&str], input: Vec<u8>, token: Option<&Token>) -> Result<Vec<u8>> {
        let args = self
            .leading_args
            .iter()
            .cloned()
            .chain(args.iter().map(OsString::from));
        let mut command = cmd(&self.program, args);
        if let Some(Token(value)) = token {
            command = command.env("GH_TOKEN", value);
        }
        let output = command
            .stdin_bytes(input)
            .stdout_capture()
            .stderr_capture()
            .unchecked()
            .run()
            .wrap_err_with(|| format!("failed to run {}", self.program.to_string_lossy()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let said = token.map_or_else(|| stderr.to_string(), |token| token.redact(&stderr));
            bail!("`gh api` failed ({}): {}", output.status, said.trim());
        }
        Ok(output.stdout)
    }
}

/// The API path of the advisory `id`. Anything that is not an advisory id is
/// refused, so that no other text becomes part of a path.
fn endpoint(id: &str) -> Result<String> {
    let pattern = Regex::new(ADVISORY_PATTERN).wrap_err("the advisory pattern does not compile")?;
    if !pattern.is_match(id) {
        bail!("{id:?} is not a GHSA id");
    }
    Ok(format!("{ADVISORIES_ENDPOINT}/{id}"))
}

impl AdvisoryApi for GhApi {
    fn published(&self) -> Result<Vec<Value>> {
        // `--slurp` wraps the pages in one array; without it `--paginate`
        // prints one array after another, which is not a JSON document.
        let args = ["api", "--paginate", "--slurp", PUBLISHED_ENDPOINT];
        flatten_pages(&self.gh(&args, Vec::new(), None)?)
    }

    fn advisory(&self, id: &str) -> Result<Value> {
        let read = || -> Result<Value> {
            let printed = self.gh(&["api", &endpoint(id)?], Vec::new(), None)?;
            let advisory: Value =
                serde_json::from_slice(&printed).wrap_err("`gh api` did not print JSON")?;
            if !advisory.is_object() {
                bail!("`gh api` did not print an object");
            }
            Ok(advisory)
        };
        // One message: the caller shows only the outermost one.
        read().map_err(|error| eyre!("failed to read advisory {id}: {error:#}"))
    }

    fn set_vulnerabilities(&self, id: &str, vulnerabilities: &[Value]) -> Result<()> {
        let write = || -> Result<()> {
            let endpoint = endpoint(id)?;
            let body = serde_json::to_vec(&json!({ "vulnerabilities": vulnerabilities }))
                .wrap_err("failed to encode the request")?;
            let args = ["api", "--method", "PATCH", &endpoint, "--input", "-"];
            self.gh(&args, body, None)?;
            Ok(())
        };
        write().map_err(|error| eyre!("failed to update advisory {id}: {error:#}"))
    }

    fn release_is_published(&self, tag: &str) -> Result<Release> {
        let read = || -> Result<Release> {
            let path = format!("{RELEASE_ENDPOINT}/{tag}");
            let printed = self.gh(&["api", &path], Vec::new(), self.release_token.as_ref())?;
            let release: Value =
                serde_json::from_slice(&printed).wrap_err("`gh api` did not print JSON")?;
            release_state(&release, tag)
        };
        read().map_err(|error| eyre!("failed to read release {tag}: {error:#}"))
    }
}

/// What `release`, as the API returned it for `tag`, says.
fn release_state(release: &Value, tag: &str) -> Result<Release> {
    let (Some(draft), Some(found)) = (
        release.get("draft").and_then(Value::as_bool),
        release.get("tag_name").and_then(Value::as_str),
    ) else {
        bail!("`gh api` did not print a release with `draft` and `tag_name`");
    };
    Ok(if found != tag {
        Release::OtherTag(found.to_owned())
    } else if draft {
        Release::Draft
    } else {
        Release::Published
    })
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
    fn an_empty_release_token_counts_as_unset_and_none_is_ever_shown() {
        assert!(Token::from_value(None).is_none());
        assert!(Token::from_value(Some(OsString::new())).is_none());
        let token = Token::from_value(Some(OsString::from("release-secret"))).unwrap();
        let api = GhApi {
            release_token: Some(token),
            ..GhApi::new()
        };
        let shown = format!("{api:?} {api:#?}");
        assert!(shown.contains("redacted"), "{shown}");
        assert!(!shown.contains("release-secret"), "{shown}");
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

        const ID: &str = "GHSA-2222-2222-2222";

        fn stub(body: &str) -> (tempfile::TempDir, GhApi) {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let script = dir.path().join("gh");
            fs::write(&script, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
            let api = GhApi::stubbed(&script);
            (dir, api)
        }

        /// A stub that records its arguments and stdin beside itself.
        const RECORD: &str = "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n\
                              cat > \"$(dirname \"$0\")/stdin\"";

        #[test]
        fn one_advisory_is_read_at_its_own_path() {
            let (dir, api) = stub(&format!("{RECORD}\necho '{{\"ghsa_id\":\"{ID}\"}}'"));
            assert_eq!(api.advisory(ID).unwrap(), json!({ "ghsa_id": ID }));
            assert_eq!(
                fs::read_to_string(dir.path().join("args")).unwrap(),
                format!("api\n{ADVISORIES_ENDPOINT}/{ID}\n")
            );
            let (_dir, api) = stub("echo '[]'");
            let error = api.advisory(ID).unwrap_err().to_string();
            assert!(
                error.contains(ID) && error.contains("not print an object"),
                "{error}"
            );
        }

        #[test]
        fn a_write_is_a_patch_holding_only_the_vulnerabilities() {
            let (dir, api) = stub(RECORD);
            api.set_vulnerabilities(ID, &[json!({ "patched_versions": "1.0.0" })])
                .unwrap();
            assert_eq!(
                fs::read_to_string(dir.path().join("args")).unwrap(),
                format!("api\n--method\nPATCH\n{ADVISORIES_ENDPOINT}/{ID}\n--input\n-\n")
            );
            assert_eq!(
                fs::read_to_string(dir.path().join("stdin")).unwrap(),
                "{\"vulnerabilities\":[{\"patched_versions\":\"1.0.0\"}]}"
            );
        }

        #[test]
        fn a_refused_request_names_the_advisory_and_what_gh_said() {
            for said in [
                "gh: Resource not accessible by integration (HTTP 403)",
                "gh: Not Found (HTTP 404)",
                "gh: Validation Failed (HTTP 422)",
            ] {
                let (_dir, api) = stub(&format!("echo '{said}' >&2\nexit 1"));
                for error in [
                    api.advisory(ID).unwrap_err(),
                    api.set_vulnerabilities(ID, &[]).unwrap_err(),
                ] {
                    let error = error.to_string();
                    assert!(error.contains(ID) && error.contains(said), "{error}");
                }
            }
        }

        #[test]
        fn a_release_is_published_only_when_it_is_that_tags_and_no_draft() {
            let answer = |json: &str| stub(&format!("{RECORD}\necho '{json}'"));
            let (dir, api) = answer("{\"draft\":false,\"tag_name\":\"v1.0.0\"}");
            assert_eq!(
                api.release_is_published("v1.0.0").unwrap(),
                Release::Published
            );
            assert_eq!(
                fs::read_to_string(dir.path().join("args")).unwrap(),
                format!("api\n{RELEASE_ENDPOINT}/v1.0.0\n")
            );
            let (_dir, api) = answer("{\"draft\":true,\"tag_name\":\"v1.0.0\"}");
            assert_eq!(api.release_is_published("v1.0.0").unwrap(), Release::Draft);
            let (_dir, api) = answer("{\"draft\":false,\"tag_name\":\"v0.9.0\"}");
            assert_eq!(
                api.release_is_published("v1.0.0").unwrap(),
                Release::OtherTag("v0.9.0".to_owned())
            );
        }

        #[test]
        fn a_release_that_cannot_be_read_is_an_error_naming_the_tag() {
            for (body, said) in [
                (
                    "echo 'gh: Not Found (HTTP 404)' >&2\nexit 1",
                    "gh: Not Found (HTTP 404)",
                ),
                ("echo 'not json'", "JSON"),
                ("echo '[]'", "`draft` and `tag_name`"),
                ("echo '{\"tag_name\":\"v1.0.0\"}'", "`draft` and `tag_name`"),
                ("echo '{\"draft\":false}'", "`draft` and `tag_name`"),
            ] {
                let (_dir, api) = stub(body);
                let error = api.release_is_published("v1.0.0").unwrap_err().to_string();
                assert!(error.contains("v1.0.0") && error.contains(said), "{error}");
            }
        }

        /// A stub that records, without writing any token down, whether it
        /// was given the injected one, some other one or none.
        const TOKEN_SEEN: &str = "case \"${GH_TOKEN-}\" in\n\
                                  release-secret) seen=injected ;;\n\
                                  *) seen=${GH_TOKEN+inherited} ;;\n\
                                  esac\n\
                                  echo \"${seen:-none}\" >> \"$(dirname \"$0\")/seen\"\n\
                                  echo '{\"draft\":false,\"tag_name\":\"v1.0.0\"}'";

        /// What the stub saw for a release request, a read and a write.
        fn tokens_seen(dir: &tempfile::TempDir, api: &GhApi) -> String {
            api.release_is_published("v1.0.0").unwrap();
            api.advisory(ID).unwrap();
            api.set_vulnerabilities(ID, &[]).unwrap();
            fs::read_to_string(dir.path().join("seen")).unwrap()
        }

        /// What a request without an injected token must see.
        fn inherited() -> &'static str {
            if std::env::var_os("GH_TOKEN").is_some() {
                "inherited"
            } else {
                "none"
            }
        }

        #[test]
        fn only_the_release_request_is_given_the_release_token() {
            let (dir, mut api) = stub(TOKEN_SEEN);
            api.release_token = Token::from_value(Some(OsString::from("release-secret")));
            let other = inherited();
            assert_eq!(
                tokens_seen(&dir, &api),
                format!("injected\n{other}\n{other}\n")
            );
        }

        #[test]
        fn without_a_release_token_every_request_inherits_the_environment() {
            let (dir, api) = stub(TOKEN_SEEN);
            let other = inherited();
            assert_eq!(
                tokens_seen(&dir, &api),
                format!("{other}\n{other}\n{other}\n")
            );
        }

        #[test]
        fn a_token_that_gh_echoes_is_not_in_the_error() {
            let (_dir, mut api) = stub("echo \"bad token $GH_TOKEN\" >&2\nexit 1");
            api.release_token = Token::from_value(Some(OsString::from("release-secret")));
            let error = api.release_is_published("v1.0.0").unwrap_err().to_string();
            assert!(error.contains("bad token [redacted]"), "{error}");
        }

        #[test]
        fn text_that_is_not_an_id_never_reaches_gh() {
            let (dir, api) = stub(RECORD);
            for bad in [
                "",
                "..",
                "GHSA-2222-2222-2222/../x",
                "GHSA-2222-2222-2222\n",
            ] {
                assert!(api.advisory(bad).is_err(), "{bad:?}");
                assert!(api.set_vulnerabilities(bad, &[]).is_err(), "{bad:?}");
            }
            assert!(!dir.path().join("args").exists());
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
                release_token: None,
            };
            assert!(api.published().is_err());
        }
    }
}
