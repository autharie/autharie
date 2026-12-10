{{- define "autharie-dataplane.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "autharie-dataplane.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name (include "autharie-dataplane.name" .) | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}

{{- define "autharie-dataplane.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
app.kubernetes.io/name: {{ include "autharie-dataplane.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/part-of: autharie
{{- end }}

{{- define "autharie-dataplane.image" -}}
{{- $tag := .root.Values.image.tag | default .root.Chart.AppVersion -}}
{{- printf "%s/%s/autharie-%s:%s" .root.Values.image.registry .root.Values.image.repository .component $tag -}}
{{- end }}

{{/*
The broker connection string every component talks to. An external broker
wins over the in-chart one, so pointing at a real one does not require
disabling anything twice. It carries the password, so it only ever goes into
the Secret, never into a pod spec.
*/}}
{{- define "autharie-dataplane.iggyUrl" -}}
{{- if .Values.iggy.externalUrl -}}
{{ .Values.iggy.externalUrl }}
{{- else -}}
{{ printf "iggy://%s:%s@%s-iggy:8090" .Values.iggy.auth.username .Values.iggy.auth.password (include "autharie-dataplane.fullname" .) }}
{{- end -}}
{{- end }}

{{/*
Fails the render rather than installing something that cannot work. A data
plane with no id or no control plane URL starts, logs an error every cycle and
does nothing -- which looks like a bug in Herald rather than a missing value.
*/}}
{{- define "autharie-dataplane.validate" -}}
{{- if and .Values.herald.enabled (not .Values.dataplane.id) -}}
{{- fail "dataplane.id is required when herald is enabled: it is the id the control plane registered for this cluster" -}}
{{- end -}}
{{- if and .Values.herald.enabled (not .Values.controlPlane.url) -}}
{{- fail "controlPlane.url is required when herald is enabled" -}}
{{- end -}}
{{- $hasClientCredentials := and .Values.controlPlane.auth.issuer (or .Values.controlPlane.auth.clientSecret .Values.controlPlane.existingSecret) -}}
{{- $hasStaticToken := or .Values.controlPlane.token .Values.controlPlane.existingSecret -}}
{{- if and .Values.herald.enabled (not (or $hasClientCredentials $hasStaticToken)) -}}
{{- fail "herald cannot authenticate: set controlPlane.auth.issuer with a client secret, or controlPlane.token" -}}
{{- end -}}
{{- if and .Values.controlPlane.auth.issuer .Values.controlPlane.token -}}
{{- fail "set controlPlane.auth.issuer or controlPlane.token, not both" -}}
{{- end -}}
{{- if and .Values.controlPlane.token .Values.controlPlane.existingSecret -}}
{{- fail "set controlPlane.token or controlPlane.existingSecret, not both" -}}
{{- end -}}
{{- $bundledIggy := and .Values.iggy.enabled (not .Values.iggy.externalUrl) -}}
{{- if and $bundledIggy (not .Values.iggy.auth.password) -}}
{{- fail "iggy.auth.password is required for the bundled broker: generate one, for example with `openssl rand -hex 24`" -}}
{{- end -}}
{{- if and $bundledIggy (eq (toString .Values.iggy.auth.password) "autharie") -}}
{{- fail "iggy.auth.password is `autharie`, the default this chart used to ship: set another one. On a data plane already installed with it, the broker keeps the old password on its volume until that volume is emptied" -}}
{{- end -}}
{{- if and .Values.operator.enabled (not .Values.operator.clusterWideSecrets) (not .Values.genesis.enabled) -}}
{{- fail "operator.clusterWideSecrets is false and genesis.enabled is false: nothing would grant the operator its Secrets, since Genesis is what binds it in each tenant namespace" -}}
{{- end -}}
{{- end }}
