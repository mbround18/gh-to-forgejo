# Authenticate as a GitHub App

Instead of `GITHUB_TOKEN`, the tool can list repos as a GitHub App:

| Variable                     | Meaning                                                                                                      |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------ |
| `GITHUB_APP_ID`              | The App's ID                                                                                                 |
| `GITHUB_APP_PRIVATE_KEY`     | PEM contents; literal `\n` is accepted. Also `_FILE` / `_BASE64`, or the older `GITHUB_APP_PRIVATE_KEY_PATH` |
| `GITHUB_APP_INSTALLATION_ID` | Optional; found from `GITHUB_OWNER` when unset                                                               |

Give the App **Contents: Read** and **Metadata: Read**, and install it on
the account with access to the repos you want.

An installation token lasts one hour, so it can't be stored with a private
mirror: Forgejo would lose access an hour later. With App auth, set
`MIRROR_GITHUB_TOKEN` to a long-lived read-only PAT for private repos. If
you don't, private repos are skipped with a warning and public ones are
mirrored as usual.
