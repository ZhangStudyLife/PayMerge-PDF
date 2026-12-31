# Code signing policy

PayMerge-PDF is maintained by [ZhangStudyLife](https://github.com/ZhangStudyLife). The maintainer is the committer, reviews outside contributions, and approves production signing requests. Maintainers with access to signing must use MFA for GitHub and SignPath.

The project is seeking free code signing from [SignPath.io](https://signpath.io/) with a certificate issued to [SignPath Foundation](https://signpath.org/). Release 7.6.1 was published without a signature. The Foundation decides whether to accept the project.

## Signing scope

The Windows executable is built from this repository on GitHub-hosted runners. The production policy requires the maintainer to approve each signing request. The signing configuration selects the PayMerge-PDF executable and checks its product name and version. The upstream PDFium DLL is bundled under its own license. The manual release workflow uses the tested build artifact from Windows CI. It verifies the returned Authenticode signature, tests the signed executable and publishes its SHA-256 digest. [Release workflow](../.github/workflows/release.yml) · [Build workflow](../.github/workflows/windows.yml) · [Artifact configuration](../.signpath/artifact-configuration.xml)

## Privacy

Invoices, screenshots, extracted fields and personal reimbursement settings are processed locally. Scanned invoices and optional payment checks use the installed Windows OCR language pack. The program never downloads a recognition model or sends material to a recognition service.

The desktop app checks GitHub for updates on request. Automatic checks at startup and every six hours are opt-in, including for settings migrated from older releases. These requests disclose the network IP address and application version to GitHub. Downloading an update retrieves the release from GitHub. The repository and Star links open GitHub in the user's browser. The CLI processes invoices locally. [GitHub Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)

## Maintainer setup

After acceptance, link this repository to the GitHub trusted build system in the SignPath project. Configure its default artifact configuration with the XML linked above. Restrict the production policy to this repository, the manual release workflow at `.github/workflows/release.yml` and the main branch, with manual approval. Give the CI token submitter access only.

Set the GitHub Actions secret `SIGNPATH_API_TOKEN` and the repository variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG` and `SIGNPATH_SIGNING_POLICY_SLUG` to the production values supplied by SignPath. Set `SIGNPATH_ENABLED=true` after setup. A new release then requires a successful signing request and a valid, timestamped signature. If approval expires, rerun the failed jobs for the same commit. [SignPath GitHub integration](https://docs.signpath.io/trusted-build-systems/github)
