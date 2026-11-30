# CSCA master list

`DE_ML_2026-10-01-11-50-52.ml` is the German CSCA master list published by the
Bundesamt für Sicherheit in der Informationstechnik (BSI), unmodified, taken
from `GermanMasterList.zip` at
<https://www.bsi.bund.de/SharedDocs/Downloads/DE/BSI/ElekAusweise/CSCA/GermanMasterList.html>
(issued 2026-10-01).
It is a CMS SignedData (`id-icao-cscaMasterList`, 2.23.136.1.1.2) holding 609
Country Signing CA certificates of 119 issuers, Japan included.

| File | SHA-256 |
| --- | --- |
| DE_ML_2026-10-01-11-50-52.ml | `2bc0f28b35d83f2fc2d1495b1c715add358dfb9ba343e9788bc27a19ced13a9f` |

The BSI permits use of the list, commercial use included, on two
conditions: the list must not be used for advertising, and its use must not
give the appearance of cooperation with the BSI. This program does neither.

Passport reading (`src/csca.rs`) uses these certificates as the only trust
anchors of Passive Authentication, on desktop, mobile and the browser alike.
The program checks the file against the SHA-256 above and trusts no anchor
when it does not match; it does not verify the list's own CMS signature.

To update, download the current zip from the page above, extract the `.ml`
unmodified, replace the file here, and update the file name in
`BUNDLED_MASTER_LIST`, the SHA-256 in `BUNDLED_MASTER_LIST_SHA256` and this
README.
