# Code signing policy · Chính sách ký số

**Status: not signed yet.** Releases up to and including 0.1.2 carry no code signature. This project intends to apply to the [SignPath Foundation](https://signpath.org), which offers free code signing for open source projects. This page describes the rules releases will follow. It will be updated when an application is accepted.

*Tình trạng: chưa ký. Các bản tới 0.1.2 chưa có chữ ký số. Dự án định xin ký miễn phí qua SignPath Foundation; trang này sẽ được cập nhật khi được duyệt.*

## What gets signed

- Only `DynamicWindows-Setup.exe`, which is both the installer and the program.
- Only files built by [GitHub Actions](.github/workflows/build.yml) from a `v*` tag in this repository, after the unit tests pass and after the file has been installed, run and uninstalled on Windows Server 2022 and 2025.
- Never a file built on someone's own computer. The project ships no third-party binaries; its libraries are open source, compiled from source, and listed in [THIRD-PARTY.txt](THIRD-PARTY.txt).

The product name in the file is always `DynamicWindows`, and its version always equals the tag. The build stops if they differ.

## Roles

| Role | Who |
|---|---|
| Committers and reviewers | [HungBB-1808](https://github.com/HungBB-1808) |
| Approvers | [HungBB-1808](https://github.com/HungBB-1808) |

Changes from anyone else are reviewed by a committer before they are merged. Each release is approved by hand. Everyone with a role must use multi-factor authentication on GitHub and on the signing service.

## Privacy

See the [privacy policy](PRIVACY.md).

## Checking a download

Until releases are signed, compare the file with `SHA256SUMS.txt` on the [release page](https://github.com/HungBB-1808/DynamicWindow/releases/latest):

```powershell
Get-FileHash .\DynamicWindows-Setup.exe
```

To report a suspicious file, open an [issue](https://github.com/HungBB-1808/DynamicWindow/issues).
