{{/*
Expand the name of the chart.
*/}}
{{- define "icn.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Create a default fully qualified app name.
*/}}
{{- define "icn.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{/*
Create chart name and version as used by the chart label.
*/}}
{{- define "icn.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Common labels
*/}}
{{- define "icn.labels" -}}
helm.sh/chart: {{ include "icn.chart" . }}
{{ include "icn.selectorLabels" . }}
{{- if .Chart.AppVersion }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
{{- end }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{/*
Selector labels
*/}}
{{- define "icn.selectorLabels" -}}
app.kubernetes.io/name: {{ include "icn.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/*
Non-empty ("true") when the configured metrics bind address is reachable from outside the pod,
that is when it is not a loopback address. Empty (falsy) for loopback, which is the default.
*/}}
{{- define "icn.metricsExposed" -}}
{{- $a := toString .Values.icn.config.metricsBindAddr -}}
{{- if not (or (hasPrefix "127." $a) (eq $a "::1")) -}}true{{- end -}}
{{- end }}
