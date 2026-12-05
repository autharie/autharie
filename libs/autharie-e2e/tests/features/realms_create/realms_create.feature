Feature: A realm is created through the IAM channel

  The console asks the control plane for a realm on a FerrisKey deployment.
  The control plane checks the realm, the name and the caller before it
  stores anything, then sends the operation to the data plane.

  @spec-realms-create-1
  Scenario: A valid name is accepted on master and the action carries it
    Given a deployment whose realms are "master" and "customers"
    When the caller asks to create the realm "partners" named "Acme Santé" from "master"
    Then the request is accepted
    And one request of kind "realms.create" is stored
    And exactly one "deployment.iam.request" action is created
    And the action operation is '{"type":"realms.create","name":"partners","display_name":"Acme Santé"}'

  @spec-realms-create-2
  Scenario: Any realm other than master is refused
    Given a deployment whose realms are "master" and "customers"
    When the caller asks to create the realm "partners" from "customers"
    Then the request is refused
    And nothing is stored and no action is created

  @spec-realms-create-3
  Scenario Outline: A name or a display name that is not valid is refused
    Given a deployment whose realms are "master" and "customers"
    When the caller asks to create the realm "<name>" named "<display>" from "master"
    Then the request is refused
    And nothing is stored and no action is created

    Examples:
      | name | display |
      | a/b | Acme |
      | ../master | Acme |
      | partners | a	b |

  @spec-realms-create-3
  Scenario: A blank display name is no display name
    Given a deployment whose realms are "master" and "customers"
    When the caller asks to create the realm "partners" named "   " from "master"
    Then the request is accepted
    And the action operation is '{"type":"realms.create","name":"partners"}'

  @spec-realms-create-4
  Scenario: A name already known on the deployment is refused before anything is stored
    Given a deployment whose realms are "master" and "customers"
    When the caller asks to create the realm "customers" from "master"
    Then the request is refused
    And nothing is stored and no action is created

  @spec-realms-create-5
  Scenario: A caller who may only view is refused
    Given a deployment whose realms are "master" and "customers"
    And a caller who may view instances but not manage them
    When the caller asks to create the realm "partners" from "master"
    Then the request is refused for lack of permission
    And nothing is stored and no action is created
