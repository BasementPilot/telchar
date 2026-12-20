# ADR 0058: Codes for payments

Date: 2026-12-20. Status: accepted.

The content of QR codes for payments is easily wrong, and then money goes nowhere. Telchar therefore makes and checks it.

**SEPA credit transfers** (`CreditTransfer`, EPC069-12, in Germany known as GiroCode): UTF-8, level M, at most version 13. **Swiss QR-bills** (`SwissPayment`,
guidelines for the QR-bill 2.3): IBAN and QR-IBAN with the fitting kind of reference, structured addresses, level M and the
cross in the middle. Check numbers, lengths, characters and amounts are checked; amounts are integers in cents.
What a transfer means, and whether an account exists, is not known here.

**The payment part is drawn, not only the code** (`PageBuilder::draw_swiss_payment`): sizes, places and texts in four languages
are prescribed. Fonts must be Arial, Frutiger, Helvetica or Liberation Sans, which only the caller can know. Texts that do not
fit are an error. For accessible files, `parent` names the structure element that gets the content.

The rules come from the public guidelines of the European Payments Council and of SIX. Alternative schemes (eBill) are
passed on without being checked.

**Checked** by reading the codes with ZXing and by the tests with examples of the guidelines. The page was not checked by a bank.
