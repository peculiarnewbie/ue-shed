import { InMemorySpanExporter, SimpleSpanProcessor } from "@opentelemetry/sdk-trace-base";
import { it } from "@effect/vitest";
import { ConfigProvider, Effect, Metric } from "effect";
import { expect } from "vitest";
import {
	aggregateHealth,
	defaultHealthInput,
	observeOperation,
	observatoryMetrics,
	operationMetrics,
	recordObservatoryCadence,
	recordObservatoryPacket,
	recordObservatoryPaintDuration,
	recordUassetOperation,
	RuntimeHealthService,
	runtimeObservabilityLayer,
	uassetMetrics
} from "./index.js";

it.effect("captures a named domain operation through the real runtime telemetry layer", () => {
	const exporter = new InMemorySpanExporter();
	return Effect.gen(function* () {
		expect(yield* observeOperation("Authoring.testOperation", Effect.succeed("done"))).toBe(
			"done"
		);
		yield* Effect.tryPromise(() => exporter.forceFlush());
		const span = exporter
			.getFinishedSpans()
			.find(({ name }) => name === "Authoring.testOperation");
		expect(span?.attributes.operation).toBe("Authoring.testOperation");
	}).pipe(
		Effect.provide(
			runtimeObservabilityLayer({
				serviceName: "ue-shed-test",
				spanProcessor: new SimpleSpanProcessor(exporter)
			})
		),
		Effect.provide(
			ConfigProvider.layer(ConfigProvider.fromUnknown({ UE_SHED_TELEMETRY_MODE: "disabled" }))
		)
	);
});

it.effect("updates operation traffic, error, and latency metrics", () =>
	Effect.gen(function* () {
		const beforeTraffic = yield* Metric.value(operationMetrics.traffic);
		const beforeErrors = yield* Metric.value(operationMetrics.errors);
		yield* observeOperation("Observability.success", Effect.void);
		yield* observeOperation("Observability.failure", Effect.fail("expected")).pipe(
			Effect.ignore
		);
		const afterTraffic = yield* Metric.value(operationMetrics.traffic);
		const afterErrors = yield* Metric.value(operationMetrics.errors);
		const latency = yield* Metric.value(operationMetrics.latency);
		expect(afterTraffic.count - beforeTraffic.count).toBe(2);
		expect(afterErrors.count - beforeErrors.count).toBe(1);
		expect(latency.count).toBeGreaterThanOrEqual(2);
	})
);

it.effect("provides disabled and console telemetry modes through Effect Config", () =>
	Effect.gen(function* () {
		const health = yield* RuntimeHealthService;
		expect((yield* health.snapshot()).telemetry).toBe("ready");
	}).pipe(
		Effect.provide(runtimeObservabilityLayer({ serviceName: "ue-shed-test" })),
		Effect.provide(
			ConfigProvider.layer(ConfigProvider.fromUnknown({ UE_SHED_TELEMETRY_MODE: "console" }))
		)
	)
);

it.effect("updates Observatory packet and paint metrics", () =>
	Effect.gen(function* () {
		const beforePackets = yield* Metric.value(observatoryMetrics.packets);
		const beforePaint = yield* Metric.value(observatoryMetrics.paintDuration);
		yield* recordObservatoryPacket({
			actorsChanged: 4,
			actorsSampled: 8,
			bytes: 288,
			decodeApplyMs: 1.5,
			producerReplacements: 1,
			sequenceGap: true
		});
		yield* recordObservatoryPaintDuration(2.25);
		yield* recordObservatoryCadence({ presentationHz: 60, sampleHz: 60 });
		const afterPackets = yield* Metric.value(observatoryMetrics.packets);
		const afterPaint = yield* Metric.value(observatoryMetrics.paintDuration);
		const sampleHz = yield* Metric.value(observatoryMetrics.sampleHz);
		expect(afterPackets.count - beforePackets.count).toBe(1);
		expect(afterPaint.count - beforePaint.count).toBe(1);
		expect(sampleHz.value).toBe(60);
	})
);

it.effect("updates bounded UAsset parse operation metrics", () =>
	Effect.gen(function* () {
		const inspectOk = Metric.withAttributes(uassetMetrics.operations, {
			operation: "inspect",
			outcome: "ok"
		});
		const inspectDuration = Metric.withAttributes(uassetMetrics.duration, {
			operation: "inspect",
			outcome: "ok"
		});
		const inspectErrors = Metric.withAttributes(uassetMetrics.errors, {
			operation: "inspect"
		});
		const inspectBytes = Metric.withAttributes(uassetMetrics.payloadBytes, {
			operation: "inspect"
		});
		const inspectDecodeErrors = Metric.withAttributes(uassetMetrics.decodeErrors, {
			operation: "inspect"
		});
		const beforeOk = yield* Metric.value(inspectOk);
		const beforeErrors = yield* Metric.value(inspectErrors);
		const beforeBytes = yield* Metric.value(inspectBytes);
		const beforeDecodeErrors = yield* Metric.value(inspectDecodeErrors);

		yield* recordUassetOperation({
			durationMs: 12.5,
			operation: "inspect",
			outcome: "ok",
			payloadBytes: 4096
		});
		yield* recordUassetOperation({
			decodeErrors: 2,
			durationMs: 8,
			operation: "inspect",
			outcome: "partial",
			payloadBytes: 1024
		});
		yield* recordUassetOperation({
			durationMs: 3,
			operation: "inspect",
			outcome: "error"
		});

		const afterOk = yield* Metric.value(inspectOk);
		const afterDuration = yield* Metric.value(inspectDuration);
		const afterErrors = yield* Metric.value(inspectErrors);
		const afterBytes = yield* Metric.value(inspectBytes);
		const afterDecodeErrors = yield* Metric.value(inspectDecodeErrors);
		expect(afterOk.count - beforeOk.count).toBe(1);
		expect(afterDuration.count).toBeGreaterThanOrEqual(1);
		expect(afterErrors.count - beforeErrors.count).toBe(1);
		expect(afterBytes.count - beforeBytes.count).toBe(5120);
		expect(afterDecodeErrors.count - beforeDecodeErrors.count).toBe(2);
	})
);

it("aggregates optional absence, reconnection, required failures, and telemetry gaps", () => {
	expect(
		aggregateHealth({
			...defaultHealthInput,
			capabilities: [{ available: false, name: "review", required: false }]
		}).status
	).toBe("healthy");
	expect(aggregateHealth({ ...defaultHealthInput, connection: "reconnecting" }).status).toBe(
		"degraded"
	);
	expect(
		aggregateHealth({
			...defaultHealthInput,
			capabilities: [{ available: false, name: "authoring", required: true }]
		}).status
	).toBe("unhealthy");
	expect(aggregateHealth({ ...defaultHealthInput, telemetry: "degraded" }).status).toBe(
		"degraded"
	);
});
