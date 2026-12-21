# Bot Discord d'incidents et d'astreinte

Spec id : `oncall`. Les tags d'acceptation sont `@spec-oncall-<n>`.

Statut : brouillon du 2026-12-20, à relire avec l'auteur de Mineral.

## Objectif

L'équipe Autharie ouvre, suit et clôt ses incidents de flotte depuis Discord, sait à tout moment qui est d'astreinte, et la personne d'astreinte est appelée quand un signal Autharie s'ouvre.

## Contexte

- Autharie a des **signals** (`libs/autharie-domain/src/signals/`). Des sondes les ouvrent et les ferment : `dataplane.heartbeat_stale`, `deployment.unreachable`, `backup.missing`, `backup.failed`, `drill.overdue`, `action.stuck`. Le code dit qu'un signal n'est pas un incident : pas de sévérité, pas de propriétaire, pas d'appel. Ce chantier ajoute ce qui manque au-dessus.
- Depuis #127, chaque ouverture et fermeture de signal est postée sur un webhook Discord (`libs/autharie-api/src/signal_notifier.rs`). Le dépôt des signals écrit la ligne `signal_notifications` dans la même requête que la transition, et un rafraîchissement n'écrit rien. Le flux d'événements du bot reprend ce mécanisme. Le webhook reste en place jusqu'à ce que le bot tourne, puis il est retiré.
- Les signals ouverts se lisent par `GET /platform/signals`, avec le droit `view_estate` (`libs/autharie-api/src/handlers/platform/signals.rs`).
- Les droits d'opérateur sont `view_estate`, `operate_fleet`, `act_on_tenant`, `manage_operators` (`libs/autharie-domain/src/platform/rights.rs`). Ils viennent uniquement du rôle de realm `autharie-operator` dans le jeton : ce rôle donne les quatre droits, il n'y a plus de table d'opérateurs (`docs/specs/platform-rights-from-token.md`). Autharie ne sait donc pas, sans jeton, si une personne est encore opératrice.
- L'agent d'un opérateur appelle déjà le backoffice avec une liste blanche de routes (`libs/autharie-api/src/delegated.rs`), et le journal d'audit nomme l'agent qui a agi (#122). Le bot suit le même modèle.
- Les actions sur la flotte sont tracées dans le journal d'audit de flotte.
- Le bot est écrit en Dart avec Mineral 5.1 (https://mineral-dart.dev/). Mineral fournit : commandes slash, sous-commandes, autocomplétion, menus contextuels, boutons, menus de sélection, modales, événements gateway, cache mémoire ou Redis, `mineral_test`. La doc ne montre pas : tâches planifiées, serveur HTTP entrant, base de données, création de threads.

Décidé par Nathael le 2026-12-20 :

- La V1 sert l'équipe Autharie seulement. Les clients viendront plus tard.
- Les incidents et les plannings d'astreinte vivent dans le control plane Autharie (Rust, Postgres, API). Tout se décide dans le control plane. Le bot récupère des informations et des actions, affiche des embeds et propose les actions reçues.
- Personne ne se connecte au bot. Le bot se connecte à l'API avec un compte de service.
- Discord est le seul canal d'appel en V1 : mention et message privé. Pas de SMS ni d'appel téléphonique.
- La V1 contient : incidents, astreintes, signals vers incidents, brouillon de post-mortem.

Pris par défaut, à confirmer :

- Trois sévérités : SEV1, SEV2, SEV3 (définitions dans le glossaire).
- Rotation hebdomadaire, relève le lundi à 10:00 Europe/Paris, une personne principale et une personne secondaire.
- Tout opérateur (rôle `autharie-operator`) peut tout faire depuis Discord. Il n'y a pas de droit plus fin, puisque le rôle donne les quatre droits.
- Délai avant relance : SEV1 5 min, SEV2 15 min, SEV3 aucune relance.

## Glossaire

| Terme | Définition | Synonyme rejeté |
| --- | --- | --- |
| Incident | Un problème reconnu par un humain, avec une sévérité, une personne responsable et une chronologie. | alerte, ticket |
| Signal | Un constat ouvert par une sonde Autharie. Existe déjà. Peut être rattaché à un incident. | alerte |
| Sévérité | SEV1 : clients impactés ou données en danger. SEV2 : service dégradé, sans perte. SEV3 : gêne mineure, peut attendre les heures ouvrées. | priorité |
| Responsable (d'incident) | L'opérateur qui a pris l'incident en charge. Un seul à la fois. | owner, assigné |
| Rotation | L'ordre des opérateurs d'astreinte et la durée d'une garde. | planning |
| Garde | Une période où un opérateur est d'astreinte, principal ou secondaire. | shift, tour |
| Remplacement | Une garde qui remplace la rotation sur une période donnée. | override |
| Appel | La notification envoyée à la personne d'astreinte pour un incident ou un signal. | page, ping |
| Prise en compte | Le geste par lequel la personne appelée dit « je l'ai vu ». Arrête les relances. | ack, acquittement |
| Chronologie | La liste horodatée de ce qui s'est passé pendant l'incident. | timeline, journal |
| Opérateur lié | Un opérateur Autharie dont l'identifiant Discord est enregistré. | |

## Qui fait quoi

```
Sondes Autharie ──► signals ──┐
                              ▼
            Control plane Autharie (Rust)
            incidents, rotations, appels, relances,
            chronologie, post-mortem, audit
                 ▲                      │
   API REST      │                      │  flux d'événements
   (le bot agit  │                      │  (le bot lit,
    pour un      │                      ▼   long polling)
    opérateur)   Bot Discord (Dart, Mineral)
                 commandes, boutons, modales, messages
                              │
                              ▼
                     Serveur Discord de l'équipe
```

- **Autharie** décide : états, droits, minuteries de relance, qui appeler. Il survit à un redémarrage du bot.
- **Autharie** décide aussi quelles actions sont possibles. Chaque incident, signal ou garde arrive avec sa liste d'actions (voir « Actions proposées »).
- **Le bot** affiche : il met les informations en forme dans des embeds et transforme chaque action reçue en bouton. Un clic devient l'appel d'API décrit par l'action. Il ne connaît aucune règle métier et ne garde aucun état. Il peut redémarrer à tout moment sans rien perdre.
- **Le bot se connecte, personne ne se connecte au bot.** Il ouvre la connexion gateway vers Discord et appelle l'API Autharie avec son compte de service. Il lit un flux d'événements par long polling. Pas de serveur HTTP, pas d'exposition réseau.

## Invariants

- Le bot n'affiche que les actions renvoyées par Autharie. Il ne calcule jamais lui-même si une action est possible (état de l'incident, sévérité, garde). [test côté bot : une liste d'actions vide donne un message sans bouton]
- Une action affichée peut être refusée au clic : Autharie revérifie l'état et les droits à chaque appel. Le message Discord est vu par tout le monde, la liste d'actions dépend de l'état, pas de la personne. [test sur l'API]
- Le bot n'agit jamais seul. Chaque écriture porte l'identifiant Discord de la personne qui a cliqué. Autharie la résout en opérateur lié et vérifie ses droits. Un compte Discord non lié reçoit un refus. [test sur l'API]
- Le jeton du bot, seul, peut lire le flux d'événements, confirmer sa lecture et enregistrer les liens Discord d'un incident. Rien d'autre. [test sur l'API]
- Chaque action faite depuis Discord apparaît dans le journal d'audit de flotte, au nom de l'opérateur, avec la mention « via Discord ». [test]
- Un incident a au plus un responsable. [type : `Option<OperatorId>`]
- Un incident résolu ne revient pas à l'état ouvert. Une rechute ouvre un nouvel incident lié au premier. [type : transitions dans un enum, test sur le service]
- Un incident n'est jamais résolu automatiquement, même quand tous ses signals sont fermés. Le bot propose, un humain décide. [test]
- À tout instant, chaque rotation désigne exactement un principal. Un trou dans le planning est refusé à l'enregistrement. [test sur le service]
- Les relances partent d'Autharie, pas du bot. Un bot arrêté retarde l'affichage mais ne perd aucun appel. [test sur le worker]
- Un événement porte un identifiant et un numéro de séquence. Le bot qui reçoit deux fois le même événement ne publie qu'un seul message. [test côté bot avec `mineral_test`]
- Le bot ne demande aucune intention privilégiée Discord (`messageContent`, `guildMembers`, `guildPresences`). [revue de configuration]

## Hors périmètre (V1)

- Les clients Autharie, leurs serveurs Discord, les incidents par organisation.
- SMS, appel téléphonique, notification push, et tout service tiers d'appel (PagerDuty, Opsgenie).
- Une page de statut publique.
- La lecture automatique de tous les messages d'un thread. Seuls les messages ajoutés explicitement entrent dans la chronologie (voir Exigences).
- L'écran console des incidents et du planning. Il aura son issue dans `autharie/console`.
- Les incidents ouverts depuis une autre source que Discord ou un signal (Grafana, Alertmanager).
- Le multi-instance du bot. Une seule instance tourne.

## Exigences fonctionnelles du bot

### Salons

| Salon | Contenu |
| --- | --- |
| `#alertes` | Un message par signal ouvert. Mis à jour quand il se ferme. |
| `#incidents` | Un message par incident, avec ses boutons. Un thread par incident pour la discussion. |
| `#astreinte` | Message de relève à chaque début de garde. Demandes d'échange. |

Les identifiants des salons et du rôle `@astreinte` sont dans la configuration du bot (`.env`).

### Incidents

1. `/incident ouvrir` ouvre une modale : titre (court, obligatoire), sévérité (menu), description (paragraphe), sujet optionnel (déploiement ou data plane, par autocomplétion). Le bot crée l'incident dans Autharie, poste le message dans `#incidents`, crée le thread, enregistre les identifiants Discord dans Autharie.
2. Le message d'incident est un embed : sévérité, titre, état, responsable, durée, signals rattachés. Ses boutons sont les actions renvoyées par Autharie. Pour un incident ouvert, ce sont **Je prends**, **Changer la sévérité**, **Ajouter une note**, **Résoudre**. Pour un incident résolu, aucune. Les noms de boutons cités dans la suite de ce document sont des exemples d'actions, pas des boutons codés dans le bot.
3. **Je prends** fait de la personne le responsable et compte comme prise en compte.
4. **Résoudre** ouvre une modale avec un résumé obligatoire. L'incident passe à résolu. Le message est mis à jour, le thread est archivé.
5. Menu contextuel sur un message : **Ajouter à la chronologie**. Le texte, l'auteur et l'heure du message entrent dans la chronologie. C'est ce qui évite l'intention `messageContent`.
6. `/incident liste` affiche les incidents ouverts. `/incident voir <id>` affiche la chronologie.
7. Chaque changement (prise en charge, sévérité, note, résolution) est aussi écrit dans le thread.

### Signals vers incidents

1. Quand un signal s'ouvre, le bot poste dans `#alertes` : type, sujet, message, heure. Boutons : **Ouvrir un incident**, **Rattacher à un incident** (menu des incidents ouverts).
2. La personne d'astreinte principale est mentionnée sur chaque nouveau signal.
3. Quand le signal se ferme, le message est modifié (barré ou coloré en vert), sans nouvelle notification.
4. Quand tous les signals d'un incident ouvert sont fermés, le bot l'écrit dans le thread et propose **Résoudre**. Il ne résout pas.

### Astreinte

1. `/astreinte qui` : principal et secondaire en ce moment, et jusqu'à quand.
2. `/astreinte planning` : les quatre prochaines semaines.
3. `/astreinte échanger <garde> <@personne>` : demande d'échange postée dans `#astreinte`, avec **Accepter** et **Refuser** visibles seulement de la personne visée. Accepter crée un remplacement.
4. `/astreinte remplacer <@personne> <début> <fin>` : remplacement direct, pour `operate_fleet`.
5. À chaque début de garde, le bot poste la relève dans `#astreinte` : qui prend, incidents ouverts, signals ouverts. Il donne le rôle `@astreinte` à la personne principale et le retire à l'ancienne.

### Appel et relance

1. Un incident SEV1 ou SEV2 ouvert, ou un signal ouvert, appelle la personne principale : mention dans le salon et message privé avec un bouton **J'ai vu**.
2. Sans prise en compte après le délai de la sévérité, Autharie relance la principale et appelle la secondaire.
3. Sans prise en compte après un second délai, Autharie appelle le rôle `@astreinte-escalade`.
4. **J'ai vu**, **Je prends** ou toute action sur l'incident arrête les relances.
5. SEV3 n'appelle pas la nuit (22:00 à 08:00 Europe/Paris). Il apparaît dans la prochaine relève.

### Post-mortem

1. `/postmortem <incident>` demande à Autharie un brouillon en Markdown et le poste en pièce jointe dans le thread.
2. Le brouillon contient : résumé, impact (sujets touchés, durée), chronologie complète, signals rattachés, sections vides « Cause », « Ce qui a marché », « Actions ».
3. Un incident SEV1 résolu sans post-mortem est rappelé dans chaque relève.

### Lier un compte

1. `/astreinte lier` répond en privé avec un lien à usage unique vers la console, valable 10 minutes. Ce lien porte un code créé par Autharie pour cet identifiant Discord.
2. La personne ouvre le lien, se connecte à la console avec FerrisKey et confirme. Autharie enregistre le lien entre l'identifiant Discord et l'utilisateur FerrisKey, seulement si son jeton a le rôle `autharie-operator`.
3. Tant qu'une personne n'est pas liée, chaque bouton lui répond en privé « compte non lié » et rien ne change.
4. `/astreinte délier` supprime le lien de la personne qui tape la commande.

## Exigences côté Autharie (Rust, ce dépôt)

Domaine (`autharie-domain/src/incidents/`, `autharie-domain/src/oncall/`) :

- `Incident { id, number, title, severity, state, responsible: Option<OperatorId>, subject: Option<SignalSubject>, signals: Vec<SignalId>, opened_at, acknowledged_at, resolved_at, resolution, follows: Option<IncidentId> }`.
- `IncidentState` : `Open`, `Acknowledged`, `Resolved`. Transitions dans le type.
- `TimelineEntry { incident_id, at, actor, kind, text }`.
- `Rotation`, `Shift`, `Override`. `OncallService::now()` renvoie principal et secondaire.
- `Page { target, reason: Incident | Signal, level, sent_at, acknowledged_at }`.
- Un worker d'escalade (comme les sondes existantes) relance selon les délais.

Persistance : tables `incidents`, `incident_signals`, `incident_timeline`, `incident_links`, `oncall_rotations`, `oncall_overrides`, `oncall_pages`, `oncall_events`, `operator_chat_accounts`.

Le flux d'événements est une table `oncall_events` (identifiant, séquence croissante, type, données JSON) écrite dans la même transaction que le changement qu'elle décrit.

## Contrat bot ↔ Autharie

### Authentification

- Le bot a un compte de service FerrisKey (client credentials) dans le realm Autharie, déclaré dans `deploy/ferriskey/terraform/`. Son jeton porte le rôle `autharie-oncall-bot`, jamais `autharie-operator` (qui donnerait les quatre droits au bot).
- Autharie reconnaît ce rôle et limite le bot à une liste blanche de routes, comme `delegated.rs` le fait pour l'agent d'un opérateur.
- Pour agir au nom d'une personne, le bot ajoute l'en-tête `X-Autharie-Acting-For: discord:<id utilisateur Discord>`. Autharie retrouve le compte lié, donc l'utilisateur FerrisKey, puis vérifie auprès de FerrisKey qu'il a encore le rôle `autharie-operator` (cache de 60 s). Un opérateur retiré dans FerrisKey ne peut plus agir depuis Discord.
- Le journal d'audit de flotte enregistre l'opérateur comme auteur et le bot comme agent, avec les colonnes ajoutées par #122.

### Actions proposées

Chaque incident, signal, appel, garde ou demande d'échange renvoyé par l'API ou porté par un événement contient un champ `actions` :

```json
"actions": [
  {
    "id": "incident.take",
    "label": "Je prends",
    "style": "primary",
    "method": "POST",
    "path": "/platform/incidents/0b8f…/take",
    "form": null
  },
  {
    "id": "incident.resolve",
    "label": "Résoudre",
    "style": "success",
    "method": "POST",
    "path": "/platform/incidents/0b8f…/resolve",
    "form": {
      "title": "Résoudre l'incident",
      "fields": [
        { "name": "summary", "label": "Résumé", "kind": "paragraph", "required": true, "max_length": 2000 }
      ]
    }
  }
]
```

- `style` : `primary`, `secondary`, `success`, `danger`. Le bot le traduit en style de bouton Discord.
- `form` absent : le clic appelle `method path` tout de suite. `form` présent : le bot ouvre une modale construite depuis `fields`, puis envoie les valeurs en JSON (une clé par `name`).
- `kind` d'un champ : `short`, `paragraph`, `select` (avec `options`). Un `select` qui dépasse ce qu'une modale Discord accepte devient un menu de sélection.
- Le `custom_id` du bouton Discord porte l'`id` de l'action et l'identifiant de l'objet. Au clic, le bot relit l'objet dans l'API et prend l'action à jour. Un bouton resté sur un vieux message ne déclenche donc jamais une action périmée.
- Après chaque action, l'API renvoie l'objet à jour avec ses nouvelles `actions`. Le bot remplace l'embed et les boutons.

Ajouter une action plus tard (par exemple « Redémarrer le data plane ») ne demande aucun changement dans le bot.

### Routes

| Méthode | Route | Rôle |
| --- | --- | --- |
| GET | `/platform/oncall/events?after=<séquence>&wait=25` | Flux d'événements, long polling, 25 s max |
| POST | `/platform/oncall/events/ack` | Le bot confirme la dernière séquence traitée |
| GET | `/platform/oncall/events/cursor` | Dernière séquence confirmée, lue au démarrage |
| POST | `/platform/incidents` | Ouvrir (avec `signal_ids` optionnels) |
| GET | `/platform/incidents?state=open` | Lister |
| GET | `/platform/incidents/{id}` | Détail et chronologie |
| POST | `/platform/incidents/{id}/take` | Prendre en charge |
| POST | `/platform/incidents/{id}/severity` | Changer la sévérité |
| POST | `/platform/incidents/{id}/notes` | Ajouter à la chronologie |
| POST | `/platform/incidents/{id}/signals` | Rattacher un signal |
| POST | `/platform/incidents/{id}/resolve` | Résoudre, avec résumé |
| PUT | `/platform/incidents/{id}/links/discord` | Identifiants salon, message, thread |
| GET | `/platform/incidents/{id}/postmortem` | Brouillon Markdown |
| POST | `/platform/oncall/pages/{id}/ack` | Prise en compte d'un appel |
| GET | `/platform/oncall/now` | Principal et secondaire |
| GET | `/platform/oncall/schedule?from=&to=` | Planning |
| POST | `/platform/oncall/overrides` | Remplacement |
| POST | `/platform/oncall/swaps` et `/swaps/{id}/accept` | Échange de garde |
| POST | `/platform/oncall/links` | Bot : crée un code de liaison pour un identifiant Discord, renvoie l'URL console |
| POST | `/platform/oncall/links/{code}/confirm` | Console : confirme la liaison avec le jeton de l'opérateur |
| DELETE | `/platform/oncall/links/discord/{id}` | Délier |

Toutes ces routes sont dans `openapi.json` (`make openapi`). Le bot peut générer son client Dart depuis ce fichier.

### Événements (contrat figé)

```json
{
  "id": "0b8f…",
  "sequence": 1042,
  "type": "incident.opened",
  "at": "2026-12-20T14:03:11Z",
  "data": { }
}
```

| Type | Données principales | Ce que fait le bot |
| --- | --- | --- |
| `signal.opened` | signal | Poste dans `#alertes` |
| `signal.closed` | signal | Modifie le message |
| `incident.opened` | incident | Poste dans `#incidents` si le message n'existe pas encore, crée le thread |
| `incident.taken` | incident, opérateur | Met à jour le message, écrit dans le thread |
| `incident.severity_changed` | incident, avant, après | Idem |
| `incident.note_added` | incident, entrée | Écrit dans le thread |
| `incident.signal_attached` | incident, signal | Met à jour le message |
| `incident.all_signals_closed` | incident | Propose **Résoudre** dans le thread |
| `incident.resolved` | incident, résumé | Met à jour, archive le thread |
| `oncall.page` | appel, cible, niveau, raison | Mention et message privé |
| `oncall.page_acknowledged` | appel | Retire le bouton **J'ai vu** |
| `oncall.shift_started` | garde, incidents et signals ouverts | Relève, rôle `@astreinte` |
| `oncall.swap_requested` | demande | Poste la demande |

Le bot traite les événements dans l'ordre de `sequence`, et confirme après traitement. Au redémarrage, il reprend après la dernière séquence confirmée.

## Exigences non fonctionnelles

- Un signal ouvert apparaît dans `#alertes` en moins de 30 secondes.
- Le bot tourne dans une image conteneur, dans le cluster de prod Autharie, une seule réplique. Secrets (jeton Discord, client FerrisKey) en Secret Kubernetes.
- Le bot redémarre sans perte : tout ce qu'il doit savoir est dans Autharie.
- Logs structurés. Une erreur d'API Autharie est affichée en privé à la personne qui a cliqué, jamais avalée.
- Tests du bot avec `mineral_test` : chaque commande, chaque bouton, la déduplication des événements.

## Acceptation

1. `@spec-oncall-1` Un opérateur lié tape `/incident ouvrir`, remplit la modale : l'incident existe dans Autharie, le message et le thread sont dans `#incidents`.
2. `@spec-oncall-2` Une personne non liée clique **Je prends** : elle reçoit « compte non lié » en privé, l'incident ne change pas.
3. `@spec-oncall-3` Un opérateur clique **Je prends** : il devient responsable, les relances de cet incident s'arrêtent, le journal d'audit de flotte le nomme « via Discord ».
4. `@spec-oncall-4` Un signal `dataplane.heartbeat_stale` s'ouvre : un message apparaît dans `#alertes` en moins de 30 s et mentionne la personne principale.
5. `@spec-oncall-5` Un incident SEV1 n'est pas pris en compte en 5 min : la principale est relancée et la secondaire appelée.
6. `@spec-oncall-6` Le bot est arrêté pendant qu'un signal s'ouvre puis redémarré : le message apparaît une fois, pas deux.
7. `@spec-oncall-7` Tous les signals d'un incident se ferment : le thread propose **Résoudre**, l'incident reste ouvert.
8. `@spec-oncall-8` Un remplacement qui laisserait une période sans principal est refusé.
9. `@spec-oncall-9` Le lundi à 10:00, la relève est postée et le rôle `@astreinte` passe à la nouvelle personne principale.
10. `@spec-oncall-10` `/postmortem` sur un incident résolu poste un fichier Markdown qui contient la chronologie complète.
11. `@spec-oncall-11` **Ajouter à la chronologie** sur un message du thread : le texte apparaît dans `/incident voir`.
12. `@spec-oncall-12` Un incident est résolu : son embed est mis à jour et n'a plus aucun bouton, parce qu'Autharie ne renvoie plus d'action.
13. `@spec-oncall-13` Une nouvelle action est ajoutée côté Autharie : elle apparaît comme bouton dans Discord sans redéployer le bot.

## Lots

| Lot | Qui | Contenu | Dépend de |
| --- | --- | --- | --- |
| A. Domaine et API incidents | Autharie | Incidents, chronologie, liens, flux d'événements, en-tête d'action pour un opérateur | — |
| B. Domaine et API astreinte | Autharie | Rotations, remplacements, échanges, `now`, liaison Discord | A (flux) |
| C. Worker d'appel | Autharie | Appels, relances, relève | A, B |
| D. Post-mortem | Autharie | Génération du brouillon | A |
| E. Bot, socle | Mineral | Client API, lecture du flux, déduplication, configuration, déploiement | contrat figé |
| F. Bot, incidents et signals | Mineral | Commandes, boutons, modales, threads | A, E |
| G. Bot, astreinte | Mineral | Commandes, relève, rôles, échanges | B, C, E |

Le lot E peut commencer dès que le contrat est figé, avec un faux serveur qui rejoue des événements.

## Questions ouvertes

| Question | Défaut proposé | Qui tranche |
| --- | --- | --- |
| Vérifier le rôle d'un opérateur lié auprès de FerrisKey à chaque action, ou faire confiance au lien jusqu'à ce qu'il expire ? | Vérifier, cache 60 s. Demande un nouvel appel d'administration FerrisKey : aujourd'hui `autharie-auth` ne fait que valider des jetons | Nathael |
| Les délais de relance et la plage de nuit | SEV1 5 min, SEV2 15 min, nuit 22:00 à 08:00 | Équipe |
| La rotation : qui, dans quel ordre, quelle durée | Hebdomadaire, relève lundi 10:00 | Équipe |
| Mineral sait-il créer et archiver un thread ? | Sinon, appel REST Discord direct depuis le bot | Auteur de Mineral |
| Mineral peut-il tourner une boucle de long polling à côté du gateway ? | Oui, une tâche Dart dans le `ready()` d'un provider | Auteur de Mineral |
| Le bug #528 (modale en `Map<String, String>`) | Utiliser `Map<String, dynamic>` | Auteur de Mineral |
| Le bot vit-il dans un dépôt `autharie/discord-bot` ? | Oui, comme la console et le MCP | Nathael |

## Risques

- Une notification Discord se rate la nuit (mode « ne pas déranger », téléphone en silencieux). Accepté en V1. La V2 ajoute une escalade hors Discord.
- Une seule instance du bot : s'il tombe, plus rien ne s'affiche. Les appels restent en file dans Autharie. Une sonde Autharie peut ouvrir un signal si le bot n'a pas confirmé d'événement depuis 5 minutes alors que le flux en contient.
- Le flux `oncall_events` grossit sans fin. Purge des événements confirmés de plus de 30 jours.

Amended: 2026-12-20 les droits viennent du rôle `autharie-operator` dans le jeton, pas d'une table : le bot a son propre rôle, la liaison Discord passe par la console, le rôle est revérifié auprès de FerrisKey.
