# Nabibia One user roles and access-control rollout

## Canonical roles

These are the eight product roles. Role names are stored as stable lowercase identifiers.

| Display name | Identifier | Scope | Intended permissions |
|---|---|---|---|
| Super Admin | `super_admin` | Platform-wide | Manage all businesses, platform users, plans, subscriptions, lifecycle states, platform settings and audit records. |
| Business Owner | `business_owner` | One business | Full control of their business, its branches, users, business settings and reports. Cannot change platform-wide settings or grant platform roles. |
| Administrator | `administrator` | One business | Manage business operations and staff. Cannot create or promote Super Admins or Business Owners. |
| Manager | `manager` | Assigned branches | Manage branch operations, staff activity, stock and branch performance only within assigned branches. |
| Accountant | `accountant` | Assigned business/branches | Read and manage permitted financial records, invoices, supplier bills, payments, expenses and finance reports. No POS checkout or user administration. |
| Salesperson | `salesperson` | Assigned branches | POS, sales, receipts and permitted customer lookup. No purchasing, finance administration or user management. |
| Storekeeper | `storekeeper` | Assigned branches | Products, stock counts, receiving, transfers and inventory movements. No financial administration or user management. |
| Viewer | `viewer` | Explicitly assigned scope | Read-only access to explicitly granted modules and branches. No create, update, delete, payment or administrative actions. |

## Non-negotiable authorization rules

1. Authorization is enforced by server-side route/service checks. Hiding a navigation item is not authorization.
2. A user cannot grant themselves a role, broaden their branch scope, activate themselves, or edit their own privilege level.
3. Only Super Admin can grant or revoke platform-wide privileges.
4. Business Owner and authorized Administrator may manage staff only inside their own business. Neither may create Super Admin or Business Owner accounts.
5. Manager, Accountant, Salesperson, Storekeeper and Viewer are always restricted to the business and branches assigned to them.
6. Branch scope must be checked on every request that reads or mutates branch-owned records, including exports, reports, nested resources and bulk actions.
7. Viewer is read-only at the API and database layers.
8. Deactivation revokes active sessions immediately. Role changes and branch assignment changes also revoke sessions so stale permissions cannot remain in use.
9. Every user, role, branch-scope and activation change is written to the append-only audit log.
10. Existing user records and business data must be preserved during migration. No production data is dropped or reset.

## Existing application compatibility

The current production code is a single-business-per-database application. Its current role enum and database check constraint support only `admin`, `manager` and `cashier`. The current navigation also uses a three-level rank check. The current database does not contain a platform customer/business registry or tenant identity on business records.

Therefore this role rollout must not be implemented as a role-name-only substitution. The implementation must:

- introduce the canonical role identifiers and a centralized permission matrix;
- retain a compatibility mapping for existing `admin`, `manager` and `cashier` accounts until an explicit owner-reviewed mapping is applied;
- implement per-role API route permissions and branch checks;
- update the Users interface to display role names, status, assigned branches and permitted actions;
- prevent privilege escalation in create/update/activate/deactivate endpoints;
- add regression tests for allowed and denied API actions;
- keep the current single-business production deployment isolated while platform-wide customer provisioning is built separately.

## Safe migration sequence

1. Back up the production database and verify that the backup can be read.
2. Add the new role constraint in a forward-only migration that preserves all existing rows. Do not deploy that migration until the matching application code is ready.
3. Add explicit branch membership support without assuming that one `branch_id` column is sufficient for users assigned to multiple branches.
4. Deploy the application and migration together to a preview/staging database.
5. Test every role against both permitted and forbidden endpoints, including direct API calls.
6. Verify legacy account mapping, password login, password reset, session revocation, audit events and branch restrictions.
7. Promote only after the staging checks pass. Keep the previous deployment available for rollback.

## Platform boundary

Super Admin is a platform role, not a synonym for the existing shop-level `admin`. It must be authenticated against a separate platform control plane or an equivalently isolated identity store. It must never be granted merely by changing a customer's local `users.role` value.

Until the platform control plane exists, the current production installation remains one business per database/deployment. Do not place unrelated customer businesses in that database.
