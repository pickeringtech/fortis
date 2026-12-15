<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.wide**, edition 1: a web service, the application `WideFixtureService` in `fixture.wide.main`.

> The wide fixture: a service of 45 routes with long names, whose briefing reaches every row cap and the ceiling.

- **Authority:** `main` takes Network and Clock. The routes reach only what the state `ExceedinglyLongNamedStateOfTheWideFixtureService` holds: no authority.
- **Routes:** 45, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** 35, in `src/errors.ft`.
- **Modules:** 33. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run .`.

### Routes

| Route | Handler | Access | Takes | Answers | `failures:` |
|---|---|---|---|---|---|
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-01` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber01` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion01` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-02` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber02` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion02` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-03` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber03` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion03` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-04` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber04` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion04` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-05` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber05` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion05` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-06` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber06` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion06` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-07` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber07` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion07` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-08` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber08` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion08` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-09` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber09` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion09` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-10` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber10` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion10` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-11` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber11` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion11` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-12` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber12` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion12` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-13` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber13` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion13` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-14` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber14` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion14` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-15` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber15` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion15` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-16` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber16` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion16` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-17` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber17` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion17` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-18` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber18` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion18` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-19` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber19` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion19` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-20` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber20` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion20` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-21` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber21` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion21` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-22` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber22` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion22` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-23` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber23` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion23` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-24` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber24` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion24` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-25` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber25` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion25` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-26` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber26` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion26` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-27` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber27` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion27` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-28` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber28` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion28` 404 |
| `GET /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-29` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber29` | anyone | path `customerIdentifier: Int<1..>` | 200 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion29` 404 |
| `POST /customers/{customerIdentifier}/accounts-of-the-customer-in-the-wide-fixture-region-30` | `ExceedinglyLongNamedStateOfTheWideFixtureService.listEveryAccountOfTheCustomerInTheWideFixtureRegionNumber30` | anyone | path `customerIdentifier: Int<1..>` | 201 `CustomerAccountInTheWideFixture` | `NoSuchCustomerAccountInTheWideFixtureRegion30` 404 |

and 15 more: `fortis agents --section routes`

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `wide.no_such_customer_account_in_region_01` | `NoSuchCustomerAccountInTheWideFixtureRegion01` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 01 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_02` | `NoSuchCustomerAccountInTheWideFixtureRegion02` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 02 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_03` | `NoSuchCustomerAccountInTheWideFixtureRegion03` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 03 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_04` | `NoSuchCustomerAccountInTheWideFixtureRegion04` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 04 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_05` | `NoSuchCustomerAccountInTheWideFixtureRegion05` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 05 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_06` | `NoSuchCustomerAccountInTheWideFixtureRegion06` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 06 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_07` | `NoSuchCustomerAccountInTheWideFixtureRegion07` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 07 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_08` | `NoSuchCustomerAccountInTheWideFixtureRegion08` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 08 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |
| `wide.no_such_customer_account_in_region_09` | `NoSuchCustomerAccountInTheWideFixtureRegion09` | `customerIdentifier: Int, regionName: String` | The customer asked for in region 09 has no account of the kind the request names, so the service answers with this error and its code, which a client matches on rather than on the message; see… |

and 26 more: `fortis agents --section errors`

### Modules

and 33 more: `fortis agents --section modules`

### Metrics

`/metrics` serves the host's request families; the head counts no observation schema of its own. Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
